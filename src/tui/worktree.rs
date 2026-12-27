//! Worktree picker, confirmation and project handoff for the terminal surface.
use super::*;
use clat_core::client_ports::presentation::PresentedText;
use serde_json::{Value, json};

pub(super) type Drafts = std::collections::HashMap<(PathBuf, Option<SessionId>), Draft>;

pub(super) struct Draft {
    input: InputBuffer,
    attachments: super::attachments::AttachmentComposer,
}

#[derive(Clone)]
pub(super) struct Switch {
    project: Project,
    client: Option<crate::host::HostClient>,
    standalone: Option<StandaloneStart>,
    problem: Option<UiMessage>,
}

#[derive(Clone)]
pub(super) struct StandaloneStart {
    pub(super) authorized: bool,
    origin: Project,
    fresh: bool,
    fork: Option<(SessionId, SessionId)>,
}

impl StandaloneStart {
    pub(super) fn activate(
        self,
        app: &mut TrustedProjectApplication,
    ) -> Result<(), crate::ApplicationError> {
        if let Some((source, child)) = self.fork {
            app.fork_worktree_from(self.origin.root(), &source, &child)
        } else if self.fresh {
            app.new_session()
        } else {
            Ok(())
        }
    }
}

#[derive(Default)]
pub(super) struct Panel {
    rows: Vec<Value>,
    filter: InputBuffer,
    selected: usize,
    page: Page,
    pending: Option<String>,
    error: Option<PresentedText>,
    scroll: usize,
    restore_path: Option<PathBuf>,
    fork: Option<SessionId>,
    checkout_path: Option<PathBuf>,
    body: Rect,
}

#[derive(Default)]
enum Page {
    #[default]
    List,
    Create(Box<Form>),
    Confirm {
        intent: Value,
        preview: Value,
        operation_id: String,
    },
    RestoreChoice {
        path: PathBuf,
        allow_branch_tip: bool,
        branch: InputBuffer,
    },
    Trust(OpenTarget),
    OpenRetry(OpenTarget, bool),
    Ready(Switch),
}

#[derive(Default)]
struct Form {
    fields: [InputBuffer; 4],
    active: usize,
    carry: bool,
    existing: bool,
    fork: bool,
}

const FIELDS: [&str; 4] = [
    "worktree.name",
    "worktree.base",
    "worktree.branch",
    "worktree.path",
];

pub(in crate::tui) enum Reply {
    List(Value),
    Preview(Value, Value),
    Applied(Value),
    Opened(Box<Switch>),
    Trust(OpenTarget),
}

impl App {
    pub(super) fn open_worktree_panel(&mut self) {
        if self.dsh.is_some() || self.dsh_connect.is_some() {
            self.flash_message(UiMessage::new("worktree.unsupported"));
            return;
        }
        self.worktree_panel = Some(Panel::default());
        self.worktree_request("list", json!({}), Reply::List);
    }

    fn worktree_request(
        &mut self,
        method: &'static str,
        params: Value,
        make_reply: impl FnOnce(Value) -> Reply + Send + 'static,
    ) {
        let Some(sender) = self.event_sender.clone() else {
            return;
        };
        let client = self.native.as_ref().map(|native| native.client.clone());
        let local = self
            .application
            .as_ref()
            .and_then(|app| app.development().ok());
        let method = format!("git.worktree.{method}");
        let Some(token) = self.begin_worktree_request() else {
            return;
        };
        std::thread::spawn(move || {
            let result = if let Some(client) = client {
                client
                    .call_with_receipt(&method, &params)
                    .map_err(|error| error.presented())
            } else if let Some(service) = local {
                service
                    .request(&method, params, None)
                    .map_err(|error| PresentedText {
                        presentation: Some(Box::new(
                            clat_core::client_ports::development::DevelopmentService::error_presentation(&error),
                        )),
                        raw: error,
                    })
            } else {
                Err(UiMessage::new("worktree.unsupported").into())
            };
            let _ = sender.send(UiEvent::Worktree(token, result.map(make_reply)));
        });
    }

    fn begin_worktree_request(&mut self) -> Option<String> {
        let panel = self.worktree_panel.as_mut()?;
        let id = uuid::Uuid::new_v4().to_string();
        panel.pending = Some(id.clone());
        panel.error = None;
        panel.checkout_path = None;
        Some(id)
    }

    pub(super) fn on_worktree_reply(
        &mut self,
        token: String,
        result: Result<Reply, PresentedText>,
    ) {
        let Some(panel) = self.worktree_panel.as_mut() else {
            return;
        };
        if panel.pending.as_deref() != Some(token.as_str()) {
            return;
        }
        panel.pending = None;
        match result {
            Err(error) => panel.show_error(error),
            Ok(Reply::List(reply)) => {
                panel.rows = reply["trees"].as_array().cloned().unwrap_or_default();
                panel.page = Page::List;
                panel.selected = 0;
            }
            Ok(Reply::Preview(intent, preview)) => {
                panel.scroll = 0;
                panel.page = Page::Confirm {
                    intent,
                    preview,
                    operation_id: uuid::Uuid::new_v4().to_string(),
                };
            }
            Ok(Reply::Applied(result)) => self.worktree_applied(result),
            Ok(Reply::Trust(target)) => panel.page = Page::Trust(target),
            Ok(Reply::Opened(target)) => {
                if self.pending_permission.is_some() || self.pending_ask_user.is_some() {
                    panel.page = Page::Ready(*target);
                } else {
                    self.switch_worktree(*target);
                }
            }
        }
    }

    fn worktree_applied(&mut self, result: Value) {
        if result["action"] == "remove" {
            self.worktree_request("list", json!({}), Reply::List);
        } else if let Some(path) = result["path"].as_str() {
            let panel = self.worktree_panel.as_ref();
            let fork = panel.and_then(|panel| {
                let Page::Confirm { operation_id, .. } = &panel.page else {
                    return None;
                };
                panel
                    .fork
                    .clone()
                    .map(|source| (source, SessionId::new(operation_id.clone())))
            });
            self.open_worktree_target(
                OpenTarget {
                    path: PathBuf::from(path),
                    fresh: result["action"] == "create",
                    fork,
                },
                false,
            );
        }
    }

    fn open_worktree_target(&mut self, target: OpenTarget, trust: bool) {
        if let Some(panel) = &mut self.worktree_panel {
            panel.page = Page::OpenRetry(target.clone(), trust);
        }
        let Some(sender) = self.event_sender.clone() else {
            return;
        };
        let client = self.native.as_ref().map(|native| native.client.clone());
        if self.clipboard_image_pending
            || !self.pending_native_steering.is_empty()
            || self
                .native
                .as_ref()
                .is_some_and(native::NativeState::has_worktree_handoff_inflight)
        {
            if let Some(panel) = &mut self.worktree_panel {
                panel.error = Some(UiMessage::new("worktree.handoff_busy").into());
            }
            return;
        }
        if client.is_none()
            && (self.running
                || self.run_start_pending
                || self.workflow_starting
                || self.compact_handle.is_some()
                || self
                    .application
                    .as_ref()
                    .is_some_and(TrustedProjectApplication::worktree_handoff_busy))
        {
            if let Some(panel) = self.worktree_panel.as_mut() {
                panel.error = Some(UiMessage::new("worktree.standalone_busy").into());
            }
            return;
        }
        let Some(id) = self.begin_worktree_request() else {
            return;
        };
        let origin = self.project.clone();
        let storage = self.worktree_storage();
        std::thread::spawn(move || {
            let result = open_target(target, trust, client, origin, storage);
            let _ = sender.send(UiEvent::Worktree(id, result));
        });
    }

    fn worktree_preview(&mut self, mut intent: Value) {
        if let Some(panel) = &mut self.worktree_panel {
            panel.fork = if intent
                .as_object_mut()
                .and_then(|params| params.remove("_fork"))
                == Some(json!(true))
            {
                if self.session_id.is_none() {
                    panel.error = Some(UiMessage::new("worktree.fork_no_turn").into());
                    return;
                }
                self.session_id.clone()
            } else {
                None
            };
            panel.restore_path = (intent["action"] == "restore")
                .then(|| intent["path"].as_str().map(PathBuf::from))
                .flatten();
        }
        self.worktree_request("preview", intent.clone(), move |preview| {
            Reply::Preview(intent, preview)
        });
    }

    pub(super) fn handle_worktree_key(&mut self, key: KeyEvent) -> bool {
        let Some(panel) = self.worktree_panel.as_mut() else {
            return false;
        };
        if self.pending_permission.is_some() || self.pending_ask_user.is_some() {
            return false;
        }
        if panel.pending.is_some() {
            return true;
        }
        if key.code == KeyCode::Esc {
            if matches!(panel.page, Page::List) {
                self.worktree_panel = None;
            } else {
                panel.page = Page::List;
                panel.error = None;
            }
            return true;
        }
        let action = panel.key(key, self.project.root(), self.locale);
        match action {
            Some(Action::Preview(intent)) => self.worktree_preview(intent),
            Some(Action::Apply(request)) => self.worktree_request("apply", request, Reply::Applied),
            Some(Action::Open(target, trust)) => self.open_worktree_target(target, trust),
            Some(Action::Switch(target)) => self.switch_worktree(*target),
            None => {}
        }
        true
    }

    pub(super) fn switch_attached_client(&mut self, client: crate::host::HostClient) {
        self.switch_worktree(Switch {
            project: self.project.clone(),
            client: Some(client),
            standalone: None,
            problem: None,
        });
    }

    fn switch_worktree(&mut self, target: Switch) {
        self.worktree_switch = Some(target);
        self.should_quit = true;
    }

    pub(super) fn worktree_shortcut_hints(&self) -> Vec<super::shortcuts_bar::Hint> {
        let Some(panel) = self.worktree_panel.as_ref() else {
            return Vec::new();
        };
        let mut items = match &panel.page {
            Page::List => vec![
                ("↑/↓", "tui.shortcuts_select"),
                ("Enter", "worktree.open_or_restore"),
                ("Alt+N", "worktree.new"),
                ("Alt+D", "tui.shortcuts_remove"),
            ],
            Page::Create(_) => vec![
                ("Tab", "tui.shortcuts_select"),
                ("Alt+C", "worktree.carry"),
                ("Alt+B", "worktree.existing_branch"),
                ("Alt+F", "worktree.fork"),
                ("Enter", "tui.shortcuts_review"),
            ],
            Page::Confirm { .. } | Page::RestoreChoice { .. } => vec![
                ("Enter", "tui.shortcuts_review"),
                ("↑/↓", "tui.shortcuts_page"),
            ],
            Page::Trust(_) => vec![("Enter", "tui.shortcuts_trust")],
            Page::OpenRetry(_, _) | Page::Ready(_) => vec![("Enter", "tui.shortcuts_open")],
        };
        if panel.checkout_path.is_some() {
            items.insert(0, ("Alt+O", "worktree.open_checkout"));
        }
        items.push(("Esc", "tui.shortcuts_back"));
        super::shortcuts_bar::hints(&items)
    }

    pub(super) fn draw_worktree_panel(&mut self, frame: &mut Frame, area: Rect) {
        let Some(panel) = self.worktree_panel.as_mut() else {
            return;
        };
        if self.pending_permission.is_some() || self.pending_ask_user.is_some() {
            return;
        }
        let size = DialogSize::Detail;
        let (head, mut rows, footer) = panel.lines(self.locale, size.inner_width(area));
        let layout = size.layout(area, head.len(), rows.len(), 1);
        panel.body = layout.body;
        let visible = usize::from(layout.body.height);
        let offset = if matches!(panel.page, Page::List) {
            selected_window_start(panel.selected, rows.len(), visible)
        } else {
            panel.scroll.min(rows.len().saturating_sub(visible))
        };
        panel.scroll = offset;
        rows = rows.into_iter().skip(offset).take(visible).collect();
        self.layout.modal(layout.outer);
        paint_dialog(
            frame,
            layout.outer,
            self.locale.text("worktree.title"),
            false,
        );
        frame.render_widget(Paragraph::new(head), layout.head);
        frame.render_widget(Paragraph::new(rows), layout.body);
        frame.render_widget(shortcut_footer(self.locale.text(footer)), layout.footer);
    }

    pub(super) fn worktree_mouse(&mut self, mouse: MouseEvent) -> bool {
        let Some(panel) = &mut self.worktree_panel else {
            return false;
        };
        if self.pending_permission.is_some() || self.pending_ask_user.is_some() {
            return false;
        }
        if mouse.kind == MouseEventKind::Moved {
            self.layout.pointer = Some((mouse.column, mouse.row));
        }
        if panel.pending.is_some() {
            return true;
        }
        let point = (mouse.column, mouse.row).into();
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) if self.layout.close.get().contains(point) => {
                self.handle_terminal_escape();
            }
            MouseEventKind::Down(MouseButton::Left) if panel.body.contains(point) => {
                let index = usize::from(mouse.row - panel.body.y) + panel.scroll;
                let in_list =
                    matches!(panel.page, Page::List) && index < panel.matching(self.locale).count();
                match &mut panel.page {
                    Page::List if in_list => panel.selected = index,
                    Page::Create(form) if index < form.fields.len() => form.active = index,
                    _ => {}
                }
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let up = mouse.kind == MouseEventKind::ScrollUp;
                let current = if matches!(panel.page, Page::List) {
                    &mut panel.selected
                } else {
                    &mut panel.scroll
                };
                *current = if up {
                    current.saturating_sub(3)
                } else {
                    current.saturating_add(3)
                };
                if matches!(panel.page, Page::List) {
                    panel.selected = panel
                        .selected
                        .min(panel.matching(self.locale).count().saturating_sub(1));
                }
            }
            _ => {}
        }
        true
    }

    pub(super) fn paste_worktree(&mut self, text: &str) {
        let Some(panel) = &mut self.worktree_panel else {
            return;
        };
        if panel.pending.is_some()
            || self.pending_permission.is_some()
            || self.pending_ask_user.is_some()
        {
            return;
        }
        let text = text.split(['\n', '\r']).next().unwrap_or_default();
        match &mut panel.page {
            Page::List => {
                panel.filter.insert_str(text);
                panel.selected = 0;
            }
            Page::Create(form) => form.fields[form.active].insert_str(text),
            Page::RestoreChoice { branch, .. } => branch.insert_str(text),
            _ => {}
        }
    }

    fn draft_session_key(&self) -> Option<SessionId> {
        self.session_id.clone().or_else(|| {
            self.native
                .as_ref()?
                .client
                .session_route_id()
                .map(|route| SessionId::new(format!("route-{route}")))
        })
    }
    pub(super) fn save_worktree_draft(&mut self) {
        if self.input.text().is_empty() && self.attachments.is_empty() {
            return;
        }
        self.worktree_drafts.insert(
            (self.project.root().to_path_buf(), self.draft_session_key()),
            Draft {
                input: std::mem::take(&mut self.input),
                attachments: std::mem::take(&mut self.attachments),
            },
        );
    }

    pub(super) fn restore_worktree_draft(&mut self) {
        if self.input.text().is_empty()
            && self.attachments.is_empty()
            && let Some(draft) = self
                .worktree_drafts
                .remove(&(self.project.root().to_path_buf(), self.draft_session_key()))
        {
            self.input = draft.input;
            self.attachments = draft.attachments;
        }
    }

    pub(super) fn next_worktree_application(&mut self) -> Result<Option<App>, String> {
        let Some(Switch {
            project,
            client,
            standalone,
            problem,
        }) = self.worktree_switch.take()
        else {
            return Ok(None);
        };
        self.save_worktree_draft();
        let fallback = standalone.as_ref().map(|start| start.origin.clone());
        let mut next = if let Some(client) = client {
            App::open_native(project, client)?
        } else {
            App::open_deferred_worktree(project, self.worktree_storage(), standalone)?
        };
        next.worktree_fallback = fallback;
        next.worktree_problem = problem;
        next.worktree_drafts = std::mem::take(&mut self.worktree_drafts);
        next.locale = self.locale;
        next.appearance = theme::appearance::Appearance::load(next.appearance.path.take());
        next.focused = self.focused;
        next.refresh_shared_settings();
        next.load_shortcut_bindings();
        Ok(Some(next))
    }

    fn worktree_storage(&self) -> Option<PathBuf> {
        self.appearance
            .path
            .as_deref()?
            .parent()?
            .parent()
            .map(Path::to_path_buf)
    }

    pub(super) fn handle_worktree_start_error(&mut self, error: String) {
        if let Some(origin) = self.worktree_fallback.take() {
            self.switch_worktree(Switch {
                project: origin,
                client: None,
                standalone: None,
                problem: Some(
                    UiMessage::new("worktree.switch_failed")
                        .arg("path", self.project.root().display().to_string())
                        .arg("detail", error),
                ),
            });
        } else {
            self.close_error = Some(format!("project initialization failed: {error}"));
            self.should_quit = true;
        }
    }
}

#[derive(Clone)]
pub(in crate::tui) struct OpenTarget {
    path: PathBuf,
    fresh: bool,
    fork: Option<(SessionId, SessionId)>,
}

fn open_target(
    intent: OpenTarget,
    trust: bool,
    client: Option<crate::host::HostClient>,
    origin: Project,
    storage: Option<PathBuf>,
) -> Result<Reply, PresentedText> {
    let project = Project::new(&intent.path);
    if let Some(client) = client {
        let target = match client.open_project_presented(project.root(), trust) {
            Ok(target) => target,
            Err(error) if !trust && error.message().key == "host.project_untrusted" => {
                return Ok(Reply::Trust(intent));
            }
            Err(error) => return Err(error),
        };
        if let Some((source, child)) = intent.fork {
            client
                .call_with_receipt(
                    "session.fork_worktree",
                    &json!({
                        "path":project.root(),"source":source,"child":child,
                    }),
                )
                .map_err(|error| error.presented())?;
            target
                .call_with_receipt("session.switch", &json!({"id":child}))
                .map_err(|error| error.presented())?;
        } else if intent.fresh {
            target
                .call_with_receipt("session.new", &json!({}))
                .map_err(|error| error.presented())?;
        }
        return Ok(Reply::Opened(Box::new(Switch {
            project,
            client: Some(target),
            standalone: None,
            problem: None,
        })));
    }
    let bootstrap = if let Some(storage) = storage {
        BootstrapApplication::open(project.clone(), storage)
    } else {
        BootstrapApplication::open_default(project.clone())
    }
    .map_err(|error| error.presentation())?;
    if !trust
        && !bootstrap
            .is_trusted()
            .map_err(|error| error.presentation())?
    {
        return Ok(Reply::Trust(intent));
    }
    Ok(Reply::Opened(Box::new(Switch {
        project,
        client: None,
        problem: None,
        standalone: Some(StandaloneStart {
            authorized: trust,
            origin,
            fresh: intent.fresh,
            fork: intent.fork,
        }),
    })))
}

enum Action {
    Preview(Value),
    Apply(Value),
    Open(OpenTarget, bool),
    Switch(Box<Switch>),
}

impl Panel {
    fn show_error(&mut self, error: PresentedText) {
        let message = error.message();
        let key = message.key;
        if key == "worktree.branch_in_use" {
            self.checkout_path = message
                .args
                .get("path")
                .and_then(Value::as_str)
                .map(PathBuf::from);
        }
        if let Some(path) = self.restore_path.clone()
            && matches!(
                key.as_str(),
                "worktree.restore_changed"
                    | "worktree.branch_in_use"
                    | "worktree.branch_missing"
                    | "worktree.restore_new_branch"
            )
        {
            self.page = Page::RestoreChoice {
                path,
                allow_branch_tip: key == "worktree.restore_changed",
                branch: InputBuffer::default(),
            };
        }
        self.error = Some(error);
    }

    fn matching(&self, locale: LocaleContext) -> impl Iterator<Item = &Value> {
        let query = self.filter.text().to_lowercase();
        self.rows.iter().filter(move |row| {
            locale.text(row_status(row)).to_lowercase().contains(&query)
                || ["path", "branch"].iter().any(|key| {
                    row[key]
                        .as_str()
                        .unwrap_or_default()
                        .to_lowercase()
                        .contains(&query)
                })
        })
    }

    fn key(&mut self, key: KeyEvent, source: &Path, locale: LocaleContext) -> Option<Action> {
        if key.code == KeyCode::Char('o')
            && key.modifiers.contains(KeyModifiers::ALT)
            && let Some(path) = &self.checkout_path
        {
            return Some(Action::Open(
                OpenTarget {
                    path: path.clone(),
                    fresh: false,
                    fork: None,
                },
                false,
            ));
        }
        match &mut self.page {
            Page::List => self.list_key(key, locale),
            Page::Create(form) => form.key(key, source),
            Page::Confirm {
                intent,
                preview,
                operation_id,
            } => match key.code {
                KeyCode::Enter => Some(Action::Apply(json!({
                    "operationId":operation_id,
                    "intent":intent,"confirmation":preview["confirmation"],
                }))),
                KeyCode::Down | KeyCode::PageDown => {
                    self.scroll =
                        self.scroll
                            .saturating_add(if key.code == KeyCode::Down { 1 } else { 6 });
                    None
                }
                KeyCode::Up | KeyCode::PageUp => {
                    self.scroll =
                        self.scroll
                            .saturating_sub(if key.code == KeyCode::Up { 1 } else { 6 });
                    None
                }
                _ => None,
            },
            Page::RestoreChoice {
                path,
                allow_branch_tip,
                branch,
            } => {
                let name = branch.text().trim();
                if key.code == KeyCode::Enter && (!name.is_empty() || *allow_branch_tip) {
                    let historical = !name.is_empty();
                    Some(Action::Preview(json!({
                        "action":"restore","path":path,"at_removed_head":historical,
                        "branch":historical.then_some(name),"accept_branch_tip":!historical,
                    })))
                } else {
                    super::keys::apply_buffer_edit_key(branch, key);
                    None
                }
            }
            Page::Trust(target) if key.code == KeyCode::Enter => {
                Some(Action::Open(target.clone(), true))
            }
            Page::Trust(_) => None,
            Page::OpenRetry(target, trust) if key.code == KeyCode::Enter => {
                Some(Action::Open(target.clone(), *trust))
            }
            Page::Ready(target) if key.code == KeyCode::Enter => {
                Some(Action::Switch(Box::new(target.clone())))
            }
            Page::OpenRetry(_, _) | Page::Ready(_) => None,
        }
    }

    fn list_key(&mut self, key: KeyEvent, locale: LocaleContext) -> Option<Action> {
        match key.code {
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down => {
                self.selected =
                    (self.selected + 1).min(self.matching(locale).count().saturating_sub(1))
            }
            KeyCode::Char('n') if key.modifiers.contains(KeyModifiers::ALT) => {
                self.page = Page::Create(Box::default())
            }
            KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::ALT) => {
                let row = self.matching(locale).nth(self.selected)?;
                if row["removed"] == true || row["current"] == true || row["managed"] != true {
                    return None;
                }
                return Some(Action::Preview(
                    json!({"action":"remove","path":row["path"]}),
                ));
            }
            KeyCode::Enter => {
                let row = self.matching(locale).nth(self.selected)?;
                let path = PathBuf::from(row["path"].as_str()?);
                return if row["removed"] == true {
                    Some(Action::Preview(json!({"action":"restore","path":path})))
                } else if row["missing"] == true || row["bare"] == true || row["current"] == true {
                    None
                } else {
                    Some(Action::Open(
                        OpenTarget {
                            path,
                            fresh: false,
                            fork: None,
                        },
                        false,
                    ))
                };
            }
            _ if super::keys::apply_buffer_edit_key(&mut self.filter, key) => self.selected = 0,
            _ => {}
        }
        None
    }
}

impl Form {
    fn key(&mut self, key: KeyEvent, source: &Path) -> Option<Action> {
        match key.code {
            KeyCode::Tab => self.active = (self.active + 1) % self.fields.len(),
            KeyCode::BackTab => {
                self.active = (self.active + self.fields.len() - 1) % self.fields.len()
            }
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::ALT) => {
                self.carry = !self.carry
            }
            KeyCode::Char('b') if key.modifiers.contains(KeyModifiers::ALT) => {
                self.existing = !self.existing
            }
            KeyCode::Char('f') if key.modifiers.contains(KeyModifiers::ALT) => {
                self.fork = !self.fork
            }
            KeyCode::Enter if !self.fields[0].text().trim().is_empty() => {
                let value = |index: usize| {
                    Some(self.fields[index].text().trim()).filter(|text| !text.is_empty())
                };
                let path = value(3).map(|path| source.join(path));
                return Some(Action::Preview(json!({
                    "action":"create","name":value(0),"base":value(1),"branch":value(2),
                    "path":path,"carry":self.carry,"existing_branch":self.existing,"_fork":self.fork,
                })));
            }
            _ => {
                super::keys::apply_buffer_edit_key(&mut self.fields[self.active], key);
            }
        }
        None
    }
}

impl Panel {
    fn lines(
        &self,
        locale: LocaleContext,
        width: usize,
    ) -> (Vec<Line<'static>>, Vec<Line<'static>>, &'static str) {
        let mut head = Vec::new();
        let (rows, footer) = self.page_lines(&mut head, locale, width);
        if self.pending.is_some() {
            head.push(Line::from(locale.text("tui.workbench_loading")));
        }
        if self.checkout_path.is_some() {
            head.push(Line::from(locale.text("worktree.open_checkout_key")));
        }
        if let Some(error) = &self.error {
            head.extend(
                wrap_text(&error.render(locale), width.max(1))
                    .into_iter()
                    .map(|line| Line::styled(line, theme::style(theme::Role::Error))),
            );
        }
        (head, rows, footer)
    }
    fn page_lines(
        &self,
        head: &mut Vec<Line<'static>>,
        locale: LocaleContext,
        width: usize,
    ) -> (Vec<Line<'static>>, &'static str) {
        match &self.page {
            Page::List => {
                head.push(Line::from(format!(
                    "{}  {}",
                    locale.text("tui.shortcuts_query"),
                    self.filter.text()
                )));
                let mut rows: Vec<_> = self
                    .matching(locale)
                    .enumerate()
                    .map(|(index, row)| {
                        selectable_row(
                            &row_label(row, locale, width),
                            self.filter.text(),
                            index == self.selected,
                        )
                    })
                    .collect();
                if rows.is_empty() && self.pending.is_none() && self.error.is_none() {
                    rows.push(Line::from(locale.text("worktree.no_matches")));
                }
                (rows, "worktree.list_keys")
            }
            Page::Create(form) => (form.lines(locale, width), "worktree.create_keys"),
            Page::Confirm {
                intent, preview, ..
            } => (
                review_lines(locale, width, intent, preview, self.fork.as_ref()),
                "worktree.confirm_keys",
            ),
            Page::RestoreChoice {
                allow_branch_tip,
                branch,
                ..
            } => {
                let key = if *allow_branch_tip {
                    "worktree.restore_choice_both"
                } else {
                    "worktree.restore_choice_historical"
                };
                let mut rows = message_lines(locale.text(key), width);
                rows.push(Line::from(format!(
                    "{}  {}",
                    locale.text("worktree.branch"),
                    branch.text()
                )));
                (rows, "worktree.confirm_keys")
            }
            Page::Trust(target) => (
                message_lines(
                    &locale.render(
                        &UiMessage::new("cli.trust_project")
                            .arg("path", target.path.display().to_string()),
                    ),
                    width,
                ),
                "worktree.confirm_keys",
            ),
            Page::OpenRetry(target, _) => (
                message_lines(&target.path.display().to_string(), width),
                "worktree.retry_keys",
            ),
            Page::Ready(target) => (
                message_lines(&target.project.root().display().to_string(), width),
                "worktree.retry_keys",
            ),
        }
    }
}

impl Form {
    fn lines(&self, locale: LocaleContext, width: usize) -> Vec<Line<'static>> {
        let column = (width / 3).clamp(5, 16);
        let mut lines = Vec::new();
        for (index, (key, value)) in FIELDS.iter().zip(&self.fields).enumerate() {
            let label = fit_display_width(locale.text(key), column);
            lines.push(selectable_row(
                &format!("{label}  {}", value.text()),
                "",
                index == self.active,
            ));
        }
        for (flag, key) in [
            (self.carry, "worktree.carry"),
            (self.existing, "worktree.existing_branch"),
            (self.fork, "worktree.fork"),
        ] {
            lines.push(Line::from(format!(
                "[{}] {}",
                if flag { 'x' } else { ' ' },
                locale.text(key)
            )));
        }
        lines
    }
}

fn review_lines(
    locale: LocaleContext,
    width: usize,
    intent: &Value,
    preview: &Value,
    fork: Option<&SessionId>,
) -> Vec<Line<'static>> {
    let key = match preview["action"].as_str() {
        Some("remove") => "worktree.remove_review",
        Some("restore") => "worktree.restore_review",
        _ if intent["carry"] == true => "worktree.carry_review",
        _ => "worktree.clean_review",
    };
    let mut rows = message_lines(locale.text(key), width);
    let location = locale.render(
        &UiMessage::new("worktree.preview")
            .arg("path", preview["path"].as_str().unwrap_or_default())
            .arg("head", preview["head"].as_str().unwrap_or_default())
            .arg("branch", preview["branch"].as_str().unwrap_or("HEAD")),
    );
    rows.extend(message_lines(&location, width));
    if preview["action"] == "create" {
        let conversation = if let Some(fork) = fork {
            locale.render(&UiMessage::new("worktree.fork_review").arg("session", fork.as_str()))
        } else {
            locale.text("worktree.new_conversation").to_owned()
        };
        rows.extend(message_lines(&conversation, width));
    }
    for path in preview["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        rows.extend(message_lines(path, width));
    }
    rows
}

fn message_lines(text: &str, width: usize) -> Vec<Line<'static>> {
    wrap_text(text, width.max(1))
        .into_iter()
        .map(Line::from)
        .collect()
}

fn row_label(row: &Value, locale: LocaleContext, width: usize) -> String {
    let branch = row["branch"]
        .as_str()
        .or(row["head"].as_str())
        .unwrap_or_default();
    let prefix = format!(
        "{}  {}  ",
        fit_display_width(branch, 20.min(width / 3)),
        locale.text(row_status(row))
    );
    let path = truncate_display_width(
        row["path"].as_str().unwrap_or_default(),
        width.saturating_sub(1 + UnicodeWidthStr::width(prefix.as_str())),
    );
    format!("{prefix}{path}")
}

fn row_status(row: &Value) -> &'static str {
    if row["removed"] == true {
        "worktree.removed"
    } else if row["missing"] == true {
        "worktree.missing"
    } else if row["current"] == true {
        "worktree.current"
    } else if row["running"] == true {
        "worktree.running"
    } else if row["dirty"] == true {
        "worktree.dirty"
    } else if row["main"] == true {
        "worktree.main"
    } else {
        "worktree.available"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn worktree_dialog_keeps_restore_confirmation_reachable_at_narrow_sizes() {
        let mut app = App::new_shell(Project::new("."), String::new());
        let path = "/a sufficiently long parent/项目工作树/feature";
        let head = "1".repeat(40);
        for (width, height) in [(60, 16), (80, 24), (120, 32)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            let row = json!({"path":path,"head":head,"branch":"feature","removed":true});
            let mut panel = Panel {
                rows: vec![row],
                ..Default::default()
            };
            let enter = KeyEvent::from(KeyCode::Enter);
            let Action::Preview(intent) = panel.key(enter, app.project.root(), app.locale).unwrap()
            else {
                panic!("a removed row should preview restore")
            };
            assert_eq!(intent["action"], "restore");
            panel.page = Page::Confirm {
                intent,
                preview: json!({"action":"restore","path":path,"head":head,"branch":"feature","confirmation":"release-witness"}),
                operation_id: "stable-operation-id".into(),
            };
            app.worktree_panel = Some(panel);
            terminal
                .draw(|frame| app.draw_worktree_panel(frame, frame.area()))
                .unwrap();
            let panel = app.worktree_panel.as_mut().unwrap();
            assert!(panel.body.height > 0 && panel.body.width > 0);
            assert!(panel.body.bottom() <= height && panel.body.right() <= width);
            for _ in 0..2 {
                let Action::Apply(request) =
                    panel.key(enter, app.project.root(), app.locale).unwrap()
                else {
                    panic!("confirm should submit the reviewed restore")
                };
                assert_eq!(request["operationId"], "stable-operation-id");
                assert_eq!(request["confirmation"], "release-witness");
            }
        }
    }
}
