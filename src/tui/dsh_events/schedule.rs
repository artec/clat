use super::*;
use crate::dsh::schedule as api;

mod form;
mod panel;

pub(super) struct Panel {
    rows: Vec<api::Entry>,
    selected: usize,
    request: u64,
    pending: bool,
    loaded: bool,
    retry_required: bool,
    notice: Option<&'static str>,
    detail: bool,
    detail_offset: usize,
    history: Option<HistoryView>,
    form: Option<form::Form>,
    confirmation: Option<Confirmation>,
}

struct Confirmation {
    action: api::Action,
    label: &'static str,
    preview: Vec<String>,
}

struct HistoryView {
    id: String,
    records: Vec<api::Delivery>,
    next: Option<String>,
    truncated: bool,
    offset: usize,
}

impl Panel {
    fn new(request: u64) -> Self {
        Self {
            rows: Vec::new(),
            selected: 0,
            request,
            pending: false,
            loaded: false,
            retry_required: false,
            notice: None,
            detail: false,
            detail_offset: 0,
            history: None,
            form: None,
            confirmation: None,
        }
    }

    fn selected(&self) -> Option<&api::Entry> {
        self.rows.get(self.selected)
    }

    fn accept(&mut self, result: Result<api::Reply, crate::dsh::client::DshApiError>) {
        self.pending = false;
        match result {
            Ok(api::Reply::List(mut rows)) => {
                let id = self.selected().map(|row| row.id.clone());
                rows.sort_by(|a, b| {
                    (a.status != api::Status::Active, &a.scheduled_at, &a.id).cmp(&(
                        b.status != api::Status::Active,
                        &b.scheduled_at,
                        &b.id,
                    ))
                });
                self.rows = rows;
                self.selected = self
                    .rows
                    .iter()
                    .position(|row| Some(&row.id) == id.as_ref())
                    .unwrap_or(0);
                self.loaded = true;
                self.retry_required = false;
            }
            Ok(api::Reply::Saved(row)) => {
                self.apply_entry(row);
                self.form = None;
                self.notice = Some("tui.dsh_schedule_saved");
            }
            Ok(api::Reply::Delivered(row)) => {
                self.apply_entry(row);
                self.notice = Some("tui.dsh_schedule_delivered");
            }
            Ok(api::Reply::Removed(id)) => {
                self.rows.retain(|row| row.id != id);
                self.selected = self.selected.min(self.rows.len().saturating_sub(1));
                self.detail = false;
                self.notice = Some("tui.dsh_schedule_removed");
            }
            Ok(api::Reply::History(page)) => self.apply_history(page),
            Err(error) => self.rejected(&error.code),
        }
    }

    fn rejected(&mut self, code: &str) {
        self.retry_required = !matches!(
            code,
            "schedule/input-invalid" | "schedule_execution_pending" | "schedule/target-archived"
        );
        self.notice = Some(match code {
            "schedule_conflict" => "tui.dsh_schedule_conflict",
            "schedule_not_found" => "tui.dsh_schedule_missing",
            "schedule/input-invalid" => "tui.dsh_schedule_invalid",
            "schedule_execution_pending" => "tui.dsh_schedule_execution_pending",
            "schedule/target-archived" => "tui.dsh_schedule_target_archived",
            "http-404" | "gateway/invocation-unavailable" => "tui.dsh_schedule_unavailable",
            _ => "tui.dsh_schedule_unknown",
        });
    }

    fn apply_entry(&mut self, entry: api::Entry) {
        if let Some(index) = self.rows.iter().position(|row| row.id == entry.id) {
            self.rows[index] = entry;
            self.selected = index;
        } else {
            self.rows.insert(0, entry);
            self.selected = 0;
        }
    }

    fn apply_history(&mut self, page: api::History) {
        let history = self.history.get_or_insert_with(|| HistoryView {
            id: page.id.clone(),
            records: Vec::new(),
            next: None,
            truncated: false,
            offset: 0,
        });
        if history.id == page.id {
            history.records.extend(page.records);
            history.next = page.next_before;
            history.truncated = page.earlier_records_unavailable;
        }
    }

    fn scroll(&mut self, delta: isize) {
        if let Some(history) = &mut self.history {
            history.offset = history
                .offset
                .saturating_add_signed(delta)
                .min(history.records.len().saturating_sub(1));
        } else if self.detail || self.confirmation.is_some() {
            self.detail_offset = self.detail_offset.saturating_add_signed(delta);
        } else {
            self.selected = self
                .selected
                .saturating_add_signed(delta)
                .min(self.rows.len().saturating_sub(1));
        }
    }
}

impl DshState {
    fn request_schedule(&mut self, action: api::Action) {
        let Some(panel) = &mut self.schedule else {
            return;
        };
        self.schedule_request = self.schedule_request.wrapping_add(1);
        let request = self.schedule_request;
        panel.request = request;
        panel.pending = true;
        panel.notice = None;
        let generation = self.generation;
        let client = self.client.clone();
        let events = self.events.clone();
        std::thread::spawn(move || {
            let result = action.execute(&client);
            let _ = events.send(DshEvent::Reply(TaskReply::Schedule {
                generation,
                request,
                result,
            }));
        });
    }
}

impl App {
    pub(in crate::tui) fn open_dsh_schedule(&mut self) {
        let Some(dsh) = self.dsh.as_mut().filter(|dsh| dsh.connected) else {
            self.flash_message(UiMessage::new("tui.dsh_connecting"));
            return;
        };
        dsh.schedule = Some(Panel::new(dsh.schedule_request));
        dsh.request_schedule(api::Action::List);
    }

    pub(in crate::tui) fn dsh_schedule_open(&self) -> bool {
        self.dsh.as_ref().is_some_and(|dsh| dsh.schedule.is_some())
    }

    pub(super) fn dsh_schedule_reply(
        &mut self,
        generation: u64,
        request: u64,
        result: Result<api::Reply, crate::dsh::client::DshApiError>,
    ) {
        if let Some(panel) = self
            .dsh
            .as_mut()
            .filter(|dsh| dsh.connected && dsh.generation == generation)
            .and_then(|dsh| dsh.schedule.as_mut())
            .filter(|panel| panel.pending && panel.request == request)
        {
            panel.accept(result);
        }
    }

    pub(in crate::tui) fn paste_dsh_schedule(&mut self, text: &str) {
        if let Some(form) = self
            .dsh
            .as_mut()
            .and_then(|dsh| dsh.schedule.as_mut())
            .filter(|panel| !panel.pending && panel.confirmation.is_none())
            .and_then(|panel| panel.form.as_mut())
        {
            form.paste(text);
        }
    }
}

impl Panel {
    fn prepare(&mut self, code: KeyCode) -> Option<Confirmation> {
        let row = self.selected()?;
        let id = row.id.clone();
        let revision = row.updated_at.clone();
        let mut preview = vec![row.title.clone()];
        let (label, action) = match code {
            KeyCode::Char('d' | 'D') => (
                "tui.dsh_schedule_confirm_delete",
                api::Action::Remove { id, revision },
            ),
            KeyCode::Char('r' | 'R') => {
                preview.push(row.prompt.clone());
                (
                    "tui.dsh_schedule_confirm_run",
                    api::Action::Run { id, revision },
                )
            }
            KeyCode::Char('p' | 'P')
                if row.status == api::Status::Active
                    || (row.status == api::Status::Paused && row.recurring()) =>
            {
                let active = row.status == api::Status::Paused;
                let label = if active {
                    "tui.dsh_schedule_confirm_resume"
                } else {
                    "tui.dsh_schedule_confirm_pause"
                };
                (
                    label,
                    api::Action::Update {
                        id,
                        revision,
                        patch: serde_json::json!({"active": active}),
                    },
                )
            }
            _ => return None,
        };
        Some(Confirmation {
            action,
            label,
            preview,
        })
    }

    fn key(&mut self, key: KeyEvent, session: Option<&str>, cwd: String) -> Option<api::Action> {
        if self.pending {
            return None;
        }
        if key.modifiers == KeyModifiers::CONTROL && matches!(key.code, KeyCode::Char('r' | 'R')) {
            self.confirmation = None;
            self.history = None;
            return Some(api::Action::List);
        }
        if self.confirmation.is_some() {
            return match key.code {
                KeyCode::Enter if key.modifiers.is_empty() && !self.retry_required => {
                    self.confirmation.take().map(|item| item.action)
                }
                KeyCode::Up => {
                    self.scroll(-1);
                    None
                }
                KeyCode::Down => {
                    self.scroll(1);
                    None
                }
                KeyCode::PageUp => {
                    self.scroll(-10);
                    None
                }
                KeyCode::PageDown => {
                    self.scroll(10);
                    None
                }
                _ => None,
            };
        }
        if let Some(form) = &mut self.form {
            if key.code == KeyCode::Enter && !key.modifiers.contains(KeyModifiers::SHIFT) {
                self.confirmation = form.review();
                self.detail_offset = 0;
                self.notice = self
                    .confirmation
                    .is_none()
                    .then_some("tui.dsh_schedule_invalid_form");
            } else {
                form.key(key);
            }
            return None;
        }
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return None;
        }
        match key.code {
            KeyCode::Up => self.scroll(-1),
            KeyCode::Down => self.scroll(1),
            KeyCode::PageUp => self.scroll(-10),
            KeyCode::PageDown => self.scroll(10),
            KeyCode::Char('n' | 'N') if self.history.is_some() => {
                let history = self.history.as_ref()?;
                let before = history.next.clone()?;
                return Some(api::Action::History {
                    id: history.id.clone(),
                    before: Some(before),
                });
            }
            code if self.history.is_none() => return self.list_key(code, session, cwd),
            _ => {}
        }
        None
    }

    fn list_key(
        &mut self,
        code: KeyCode,
        session: Option<&str>,
        cwd: String,
    ) -> Option<api::Action> {
        if !self.loaded || self.retry_required {
            return None;
        }
        match code {
            KeyCode::Enter => {
                self.detail = self.selected().is_some();
                self.detail_offset = 0;
            }
            KeyCode::Char('a' | 'A') => self.form = Some(form::Form::new(session, cwd)),
            KeyCode::Char('e' | 'E') => {
                self.form = self
                    .selected()
                    .cloned()
                    .map(|entry| form::Form::edit(entry, cwd))
            }
            KeyCode::Char('h' | 'H') => {
                return Some(api::Action::History {
                    id: self.selected()?.id.clone(),
                    before: None,
                });
            }
            code => {
                if let Some(review) = self.prepare(code) {
                    self.confirmation = Some(review);
                    self.detail_offset = 0;
                    self.notice = None;
                }
            }
        }
        None
    }

    fn back(&mut self) -> bool {
        if self.confirmation.take().is_some()
            || self.form.take().is_some()
            || self.history.take().is_some()
        {
            return true;
        }
        std::mem::take(&mut self.detail)
    }
}

impl App {
    pub(in crate::tui) fn dsh_schedule_key(&mut self, key: KeyEvent) -> bool {
        let Some(dsh) = &mut self.dsh else {
            return false;
        };
        let session = dsh.current_session().map(str::to_owned);
        let cwd = dsh.cwd();
        let Some(panel) = &mut dsh.schedule else {
            return false;
        };
        if key.code == KeyCode::Esc {
            if !panel.back() {
                dsh.schedule = None;
            }
            return true;
        }
        if dsh.connected
            && let Some(action) = panel.key(key, session.as_deref(), cwd)
        {
            dsh.request_schedule(action);
        }
        true
    }
}
