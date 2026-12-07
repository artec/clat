use super::*;
use crate::host::HostClient;
use clat_core::client_ports::subagents::{
    SubagentListDto, SubagentRole, SubagentRunItemDto, SubagentRunStatus,
};
use serde_json::json;

const REFRESH_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct SubagentState {
    request: String,
    loading: bool,
    failed: bool,
    list: SubagentListDto,
    cancel_target: Option<String>,
    confirm_stop: bool,
    cancelling: bool,
    refresh_after_turn: bool,
    next_refresh: Option<Instant>,
}

pub(in crate::tui) struct SubagentRequest {
    epoch: u64,
    selection: u64,
    request: String,
    session: Option<SessionId>,
}

pub(in crate::tui) enum SubagentReply {
    List(Result<SubagentListDto, String>),
    Cancel(Result<bool, String>),
}

impl View {
    fn is_subagents(self) -> bool {
        matches!(
            self,
            Self::Subagents | Self::SubagentDetail | Self::SubagentCancel
        )
    }
}

impl SubagentState {
    pub(super) fn len(&self) -> usize {
        self.list.items.len()
    }

    pub(super) fn busy(&self) -> bool {
        self.cancelling
    }
}

impl App {
    pub(super) fn open_workbench_subagents(&mut self) {
        let view = self.workbench.as_mut().expect("workbench");
        view.view = View::Subagents;
        if self.dsh.is_some() {
            self.refresh_dsh_subagent_catalog();
            return;
        }
        self.request_subagents(None);
    }

    pub(in crate::tui) fn subagent_repaint_deadline(&self) -> Option<Instant> {
        let view = self.workbench.as_ref()?;
        let state = &view.subagents;
        let visible = self.workbench_docked() || self.workbench_is_modal();
        if visible
            && view.view.is_subagents()
            && !state.loading
            && view.view != View::SubagentCancel
            && (self.running
                || state.refresh_after_turn
                || state
                    .list
                    .items
                    .iter()
                    .any(|item| item.status == SubagentRunStatus::Running))
        {
            state.next_refresh
        } else {
            None
        }
    }

    pub(in crate::tui) fn schedule_final_subagent_refresh(&mut self) {
        if let Some(view) = self
            .workbench
            .as_mut()
            .filter(|view| view.view.is_subagents())
        {
            view.subagents.refresh_after_turn = true;
            view.subagents.next_refresh = Some(Instant::now());
        }
    }

    pub(in crate::tui) fn poll_subagents(&mut self) {
        if self
            .subagent_repaint_deadline()
            .is_some_and(|at| Instant::now() >= at)
        {
            self.request_subagents(None);
        }
    }

    fn request_subagents(&mut self, child: Option<String>) {
        let native = self.native_plugin_context();
        let request = uuid::Uuid::new_v4().to_string();
        let view = self.workbench.as_mut().expect("workbench");
        if view.subagents.loading && child.is_none() {
            return;
        }
        view.subagents.request.clone_from(&request);
        view.subagents.refresh_after_turn = false;
        view.subagents.loading = true;
        view.subagents.cancelling = child.is_some();
        view.subagents.failed = false;
        view.subagents.next_refresh = Some(Instant::now() + REFRESH_INTERVAL);
        if let Some((client, epoch, selection)) = native
            && let Some(ui) = self.event_sender.clone()
        {
            let scope = SubagentRequest {
                epoch,
                selection,
                request,
                session: self.session_id.clone(),
            };
            thread::spawn(move || {
                let reply = read_host_subagents(client, &scope, child.as_deref());
                let _ = ui.send(UiEvent::Native(native::NativeEvent::Subagents(
                    scope, reply,
                )));
            });
        } else {
            let result = self.local_subagent_request(child.as_deref());
            self.update_subagent_view(result);
        }
    }

    fn local_subagent_request(&self, child: Option<&str>) -> SubagentReply {
        let app = self.application.as_ref().filter(|_| self.native.is_none());
        let missing = || String::new();
        if let Some(child) = child {
            SubagentReply::Cancel(app.ok_or_else(missing).and_then(|app| {
                app.cancel_subagent(child)
                    .map_err(|error| error.to_string())
            }))
        } else {
            SubagentReply::List(
                app.ok_or_else(missing)
                    .and_then(|app| app.subagent_list().map_err(|error| error.to_string())),
            )
        }
    }

    pub(in crate::tui) fn receive_subagent_reply(
        &mut self,
        scope: SubagentRequest,
        reply: SubagentReply,
    ) {
        if self.native_selection_identity() != Some((scope.epoch, scope.selection))
            || self.session_id != scope.session
            || self.workbench.as_ref().is_none_or(|view| {
                !view.view.is_subagents() || view.subagents.request != scope.request
            })
        {
            return;
        }
        self.update_subagent_view(reply);
    }

    fn update_subagent_view(&mut self, reply: SubagentReply) {
        let owner = if self.native.is_some() {
            self.session_id.clone()
        } else {
            self.application
                .as_ref()
                .and_then(|app| app.current_session_id())
                .or_else(|| self.session_id.clone())
        };
        let view = self.workbench.as_mut().expect("workbench");
        view.subagents.loading = false;
        view.subagents.cancelling = false;
        match reply {
            SubagentReply::List(Ok(mut list)) => {
                list.items.retain(|item| {
                    owner
                        .as_ref()
                        .is_some_and(|id| id.as_str() == item.parent_session_id)
                });
                let selected = view
                    .subagents
                    .list
                    .items
                    .get(view.selection)
                    .map(|item| item.session_id.as_str());
                let index = selected
                    .and_then(|id| list.items.iter().position(|item| item.session_id == id));
                if index.is_none() && view.view == View::SubagentDetail {
                    view.view = View::Subagents;
                }
                view.selection =
                    index.unwrap_or_else(|| view.selection.min(list.items.len().saturating_sub(1)));
                view.subagents.list = list;
            }
            SubagentReply::List(Err(_)) => view.subagents.failed = true,
            SubagentReply::Cancel(result) => {
                view.subagents.cancel_target = None;
                view.view = View::Subagents;
                let key = match result {
                    Ok(true) => "tui.subagent_stop_requested",
                    Ok(false) => "tui.subagent_already_settled",
                    Err(_) => "tui.subagent_stop_failed",
                };
                self.flash_message(UiMessage::new(key));
                self.request_subagents(None);
            }
        }
    }

    pub(super) fn handle_subagents_key(&mut self, key: KeyEvent) -> bool {
        let Some(view) = self
            .workbench
            .as_mut()
            .filter(|view| view.view.is_subagents())
        else {
            return false;
        };
        match view.view {
            View::Subagents => self.subagent_list_key(key),
            View::SubagentDetail => self.subagent_detail_key(key),
            View::SubagentCancel => self.subagent_confirm_key(key),
            _ => unreachable!(),
        }
        true
    }

    fn subagent_list_key(&mut self, key: KeyEvent) {
        let view = self.workbench.as_mut().expect("workbench");
        match key.code {
            KeyCode::Esc => self.dismiss_workbench(),
            KeyCode::Char('r' | 'R') => self.request_subagents(None),
            KeyCode::Up | KeyCode::Char('k') => view.selection = view.selection.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => {
                view.selection = super::scroll_row(view.selection, view.subagents.len(), 1)
            }
            KeyCode::Enter if view.subagents.len() > 0 => {
                view.view = View::SubagentDetail;
                view.offset.set(0);
            }
            KeyCode::Char('d' | 'D') if cancel_modifiers(key) => view.confirm_subagent_cancel(),
            _ => {}
        }
    }

    fn subagent_detail_key(&mut self, key: KeyEvent) {
        let view = self.workbench.as_mut().expect("workbench");
        let Some(item) = view.subagents.list.items.get(view.selection) else {
            return;
        };
        let scroll = match key.code {
            KeyCode::Up => -1,
            KeyCode::Down => 1,
            KeyCode::PageUp => -10,
            KeyCode::PageDown => 10,
            KeyCode::Esc => {
                view.view = View::Subagents;
                return;
            }
            KeyCode::Char('v' | 'V') if key.modifiers == KeyModifiers::ALT => {
                let detail = subagent_detail(item, self.locale);
                self.layout.viewer = Some(block_viewer::Viewer::open(
                    detail,
                    self.conversation_scroll_from_bottom,
                ));
                return;
            }
            KeyCode::Char('c' | 'C') => {
                let text = item
                    .error
                    .as_ref()
                    .or(item.summary.as_ref())
                    .cloned()
                    .unwrap_or_else(|| subagent_detail(item, self.locale));
                self.copy_block_text(&text);
                return;
            }
            KeyCode::Char('d' | 'D') if cancel_modifiers(key) => {
                view.confirm_subagent_cancel();
                return;
            }
            _ => return,
        };
        view.offset
            .set(view.offset.get().saturating_add_signed(scroll));
    }

    fn subagent_confirm_key(&mut self, key: KeyEvent) {
        let view = self.workbench.as_mut().expect("workbench");
        let state = &mut view.subagents;
        if state.busy()
            || key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
        {
            return;
        }
        let child = state.cancel_target.clone();
        match key.code {
            KeyCode::Left => state.confirm_stop = false,
            KeyCode::Right => state.confirm_stop = true,
            KeyCode::Enter if state.confirm_stop => self.request_subagents(child),
            KeyCode::Char('y' | 'Y') => self.request_subagents(child),
            KeyCode::Esc | KeyCode::Enter | KeyCode::Char('n' | 'N') => {
                view.view = View::Subagents;
                state.cancel_target = None;
            }
            _ => {}
        }
    }

    pub(super) fn subagent_lines(
        &self,
        view: &Workbench,
        width: usize,
        visible: usize,
    ) -> Vec<Line<'static>> {
        let state = &view.subagents;
        match view.view {
            View::SubagentCancel => return self.subagent_confirmation_lines(state, width),
            View::SubagentDetail => {
                let Some(item) = state.list.items.get(view.selection) else {
                    return Vec::new();
                };
                let rows = wrap_text(&subagent_detail(item, self.locale), width);
                let first = workbench_page_start(&view.offset, rows.len(), visible);
                return rows
                    .into_iter()
                    .skip(first)
                    .take(visible)
                    .map(Line::from)
                    .collect();
            }
            _ => {}
        }
        let key = if state.failed {
            Some("tui.workbench_unavailable")
        } else if state.list.items.is_empty() {
            Some(if state.loading {
                "tui.workbench_loading"
            } else if state.list.enabled {
                "tui.subagent_empty"
            } else {
                "tui.subagent_disabled"
            })
        } else {
            None
        };
        if let Some(key) = key {
            return wrap_text(self.locale.text(key), width)
                .into_iter()
                .map(Line::from)
                .collect();
        }
        let first = view.selection.saturating_add(1).saturating_sub(visible);
        state
            .list
            .items
            .iter()
            .enumerate()
            .skip(first)
            .take(visible)
            .map(|(index, item)| {
                let last = state
                    .list
                    .items
                    .get(index + 1)
                    .is_none_or(|next| next.depth < item.depth);
                subagent_row(item, width, index == view.selection, last, self.locale)
            })
            .collect()
    }

    fn subagent_confirmation_lines(
        &self,
        state: &SubagentState,
        width: usize,
    ) -> Vec<Line<'static>> {
        if state.busy() {
            return vec![Line::raw(self.locale.text("tui.workbench_loading"))];
        }
        let task = state
            .list
            .items
            .iter()
            .find(|item| Some(&item.session_id) == state.cancel_target.as_ref());
        let mut rows: Vec<_> = wrap_text(self.locale.text("tui.subagent_confirm_stop"), width)
            .into_iter()
            .map(Line::from)
            .collect();
        if let Some(item) = task {
            rows.push(Line::raw(truncate_display_width(
                &single_line(&item.task_preview),
                width,
            )));
        }
        rows.push(popup::selectable_row(
            self.locale.text("tui.subagent_keep_running"),
            "",
            !state.confirm_stop,
        ));
        rows.push(popup::selectable_row(
            self.locale.text("tui.subagent_stop"),
            "",
            state.confirm_stop,
        ));
        rows
    }
}

impl Workbench {
    fn confirm_subagent_cancel(&mut self) {
        if let Some(item) = self
            .subagents
            .list
            .items
            .get(self.selection)
            .filter(|item| item.status == SubagentRunStatus::Running)
        {
            self.subagents.cancel_target = Some(item.session_id.clone());
            self.subagents.confirm_stop = false;
            self.view = View::SubagentCancel;
        }
    }
}

fn read_host_subagents(
    client: HostClient,
    scope: &SubagentRequest,
    child: Option<&str>,
) -> SubagentReply {
    let session = scope.session.as_ref().map(SessionId::as_str);
    if let Some(child) = child {
        SubagentReply::Cancel(
            client
                .call(
                    "subagent.cancel",
                    &json!({"sessionId": session, "childSessionId": child}),
                )
                .and_then(|value| value["cancelled"].as_bool().ok_or_else(String::new)),
        )
    } else {
        SubagentReply::List(
            client
                .call("subagent.list", &json!({"sessionId": session}))
                .and_then(|value| serde_json::from_value(value).map_err(|error| error.to_string())),
        )
    }
}

fn subagent_row(
    item: &SubagentRunItemDto,
    width: usize,
    selected: bool,
    last: bool,
    locale: LocaleContext,
) -> Line<'static> {
    let tree = if item.depth == 0 {
        String::new()
    } else {
        format!(
            "{}{}",
            "  ".repeat(usize::from(item.depth.saturating_sub(1).min(8))),
            if last {
                glyphs::choose("└─ ", "\x60- ")
            } else {
                glyphs::choose("├─ ", "|- ")
            }
        )
    };
    let prefix = format!(
        "{tree}{} {} ",
        status_mark(item.status),
        locale.text(role_key(item.role))
    );
    let stats = format!("  {}", subagent_stats(item));
    let remaining = width.saturating_sub(prefix.width() + stats.width());
    let task = if item.task_preview.is_empty() {
        locale.text("tui.subagent_past_run").to_owned()
    } else {
        single_line(&item.task_preview)
    };
    popup::selectable_line(
        vec![
            Span::styled(prefix, status_style(item.status)),
            Span::raw(truncate_display_width(&task, remaining)),
            Span::styled(stats, theme::style(theme::Role::Faint)),
        ],
        selected,
    )
}

fn subagent_detail(item: &SubagentRunItemDto, locale: LocaleContext) -> String {
    let title = format!(
        "{} · {} · {}",
        locale.text(role_key(item.role)),
        locale.text(status_key(item.status)),
        subagent_stats(item)
    );
    let mut details = vec![title];
    if !item.task_preview.is_empty() {
        details.push(format!(
            "{}\n{}",
            locale.text("tui.subagent_task"),
            item.task_preview
        ));
    }
    for (text, key) in [
        (
            item.summary.as_ref(),
            if item.status == SubagentRunStatus::Completed {
                "tui.subagent_summary"
            } else {
                "tui.subagent_recent_output"
            },
        ),
        (item.error.as_ref(), "tui.subagent_error"),
    ] {
        if let Some(text) = text {
            let displayed: String = text
                .chars()
                .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
                .collect();
            details.push(format!("{}\n{displayed}", locale.text(key)));
        }
    }
    details.push(format!(
        "{}\n{}",
        locale.text("tui.subagent_run_id"),
        item.session_id
    ));
    details.join("\n\n")
}

fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn cancel_modifiers(key: KeyEvent) -> bool {
    !key.modifiers
        .intersects(KeyModifiers::ALT | KeyModifiers::SUPER)
}

fn status_mark(status: SubagentRunStatus) -> &'static str {
    match status {
        SubagentRunStatus::Running => glyphs::choose("●", "*"),
        SubagentRunStatus::Completed => glyphs::choose("✓", "+"),
        SubagentRunStatus::Cancelled => glyphs::choose("○", "o"),
        SubagentRunStatus::Failed => glyphs::choose("×", "x"),
    }
}

fn subagent_stats(item: &SubagentRunItemDto) -> String {
    let elapsed = item
        .elapsed_ms
        .map_or_else(|| "–".to_owned(), |ms| format!("{}s", ms / 1000));
    format!(
        "{elapsed} · {}↑ {}↓",
        format_tokens(item.input_tokens),
        format_tokens(item.output_tokens)
    )
}

fn role_key(role: SubagentRole) -> &'static str {
    match role {
        SubagentRole::Explorer => "tui.subagent_role_explorer",
        SubagentRole::Reviewer => "tui.subagent_role_reviewer",
    }
}

fn status_key(status: SubagentRunStatus) -> &'static str {
    match status {
        SubagentRunStatus::Running => "tui.subagent_running",
        SubagentRunStatus::Completed => "tui.subagent_completed",
        SubagentRunStatus::Cancelled => "tui.subagent_cancelled",
        SubagentRunStatus::Failed => "tui.subagent_failed",
    }
}

fn status_style(status: SubagentRunStatus) -> Style {
    let palette = theme::current();
    Style::default().fg(match status {
        SubagentRunStatus::Running => palette.accent_running,
        SubagentRunStatus::Completed => palette.accent_success,
        SubagentRunStatus::Cancelled => palette.gray,
        SubagentRunStatus::Failed => palette.accent_error,
    })
}

#[cfg(all(test, feature = "runtime-tests"))]
mod tests {
    use super::*;
    use crate::tui::snapshot_tests::{Harness, harness_native};

    fn row(id: &str, parent: &SessionId, status: SubagentRunStatus) -> SubagentRunItemDto {
        SubagentRunItemDto {
            session_id: id.into(),
            parent_session_id: parent.as_str().into(),
            role: SubagentRole::Explorer,
            task_preview: format!("Inspect {id}"),
            status,
            started_at_ms: 100,
            elapsed_ms: Some(1500),
            input_tokens: 32,
            output_tokens: 10,
            summary: Some(format!("Summary for {id}")),
            error: None,
            depth: 1,
        }
    }

    #[test]
    fn subagent_tab_renders_tree_drills_detail_and_requires_confirm_to_cancel() {
        let mut harness = Harness::trusted("subagent-workbench", 80, 24);
        let session = SessionId::new("supervision-fixture");
        harness.app.session_id = Some(session.clone());
        harness.app.select_workbench_tab(7);
        harness
            .app
            .update_subagent_view(SubagentReply::List(Ok(SubagentListDto {
                enabled: true,
                items: vec![
                    row("active-run", &session, SubagentRunStatus::Running),
                    row("finished-run", &session, SubagentRunStatus::Completed),
                ],
            })));
        let projection = harness.draw_projection();
        assert!(projection.contains("Inspect active-run"));
        assert!(projection.contains(glyphs::choose("└─", "\x60-")));
        harness.key(KeyCode::Enter);
        assert_eq!(
            harness.app.workbench.as_ref().unwrap().view,
            View::SubagentDetail
        );
        harness.key_with_modifiers(KeyCode::Char('v'), KeyModifiers::ALT);
        assert!(harness.app.viewer_active());
        assert!(harness.draw_projection().contains("Summary for active-run"));
        harness.key(KeyCode::Esc);
        harness.key(KeyCode::Char('d'));
        let workbench = harness.app.workbench.as_ref().unwrap();
        assert!(workbench.tab_locked());
        assert!(!workbench.subagents.confirm_stop);
        assert_eq!(
            workbench.subagents.cancel_target.as_deref(),
            Some("active-run")
        );
        harness.key(KeyCode::Tab);
        assert!(harness.app.workbench.as_ref().unwrap().tab_locked());
        let request = harness
            .app
            .workbench
            .as_ref()
            .unwrap()
            .subagents
            .request
            .clone();
        harness.key(KeyCode::Enter);
        let workbench = harness.app.workbench.as_ref().unwrap();
        assert_eq!(workbench.view, View::Subagents);
        assert_eq!(workbench.subagents.request, request);
        harness.key(KeyCode::Char('j'));
        harness.key_with_modifiers(KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert_eq!(
            harness.app.workbench.as_ref().unwrap().view,
            View::Subagents
        );
        assert_eq!(harness.app.session_id.as_ref(), Some(&session));
        assert!(harness.app.conversation.is_empty());
    }

    #[test]
    fn stale_native_subagent_reply_is_discarded() {
        let mut harness = harness_native("stale-subagents", false);
        let session = SessionId::new("selected-subagents");
        let other = SessionId::new("previous-subagents");
        harness.app.session_id = Some(session.clone());
        harness.app.select_workbench_tab(7);
        let (epoch, selection) = harness.app.native_selection_identity().unwrap();
        let request = harness
            .app
            .workbench
            .as_ref()
            .unwrap()
            .subagents
            .request
            .clone();
        for (epoch, selection, request, owner) in [
            (epoch + 1, selection, request.clone(), session.clone()),
            (epoch, selection + 1, request.clone(), session.clone()),
            (epoch, selection, "stale".to_owned(), session.clone()),
            (epoch, selection, request.clone(), other),
        ] {
            harness.app.receive_subagent_reply(
                SubagentRequest {
                    epoch,
                    selection,
                    request,
                    session: Some(owner),
                },
                SubagentReply::List(Ok(SubagentListDto {
                    enabled: true,
                    items: vec![row("stale", &session, SubagentRunStatus::Completed)],
                })),
            );
            assert_eq!(harness.app.workbench.as_ref().unwrap().subagents.len(), 0);
        }
        harness.app.receive_subagent_reply(
            SubagentRequest {
                epoch,
                selection,
                request,
                session: Some(session.clone()),
            },
            SubagentReply::List(Ok(SubagentListDto {
                enabled: true,
                items: vec![row("current", &session, SubagentRunStatus::Completed)],
            })),
        );
        assert_eq!(harness.app.workbench.as_ref().unwrap().subagents.len(), 1);
    }
}
