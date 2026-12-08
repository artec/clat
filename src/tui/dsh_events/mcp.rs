use super::*;
use crate::dsh::{client::DshApiError, mcp as api};

mod advanced;
mod panel;

#[derive(Default)]
pub(super) struct State {
    stream: Option<api::Frame>,
    dialog: Option<Dialog>,
    request: u64,
}

#[derive(Default)]
struct Dialog {
    config: Option<api::Config>,
    selected: Option<String>,
    confirmation: Option<Confirmation>,
    form: Option<ServerForm>,
    advanced: Option<advanced::AdvancedForm>,
    credential: Option<advanced::CredentialForm>,
    pending: bool,
    notice: Option<UiMessage>,
}

struct Confirmation {
    name: String,
    label: &'static str,
    action: api::Action,
}

struct ServerForm {
    original: Option<api::Endpoint>,
    http: bool,
    field: usize,
    name: InputBuffer,
    address: InputBuffer,
    args: InputBuffer,
}

impl Default for ServerForm {
    fn default() -> Self {
        Self {
            original: None,
            http: true,
            field: 0,
            name: InputBuffer::new(Vec::new()),
            address: InputBuffer::new(Vec::new()),
            args: InputBuffer::new(Vec::new()),
        }
    }
}

impl ServerForm {
    fn for_existing(name: &str, endpoint: api::Endpoint) -> Self {
        let mut form = Self {
            field: 1,
            http: matches!(endpoint, api::Endpoint::Http { .. }),
            ..Self::default()
        };
        form.name.insert_str(name);
        match &endpoint {
            api::Endpoint::Http { url } => form.address.insert_str(url),
            api::Endpoint::Stdio { command, args } => {
                form.address.insert_str(command);
                form.args
                    .insert_str(&serde_json::to_string(args).unwrap_or_default());
            }
        }
        form.original = Some(endpoint);
        form
    }

    fn name_locked(&self) -> bool {
        self.original.is_some() && self.field == 0
    }

    fn field_count(&self) -> usize {
        if self.http { 2 } else { 3 }
    }

    fn buffer(&mut self) -> &mut InputBuffer {
        match self.field {
            0 => &mut self.name,
            1 => &mut self.address,
            _ => &mut self.args,
        }
    }

    fn endpoint(&self) -> Option<api::Endpoint> {
        let address = self.address.text().trim();
        if address.is_empty() {
            return None;
        }
        if self.http {
            let url = url::Url::parse(address).ok()?;
            if !matches!(url.scheme(), "http" | "https")
                || !url.username().is_empty()
                || url.password().is_some()
            {
                return None;
            }
            Some(api::Endpoint::Http {
                url: address.to_owned(),
            })
        } else {
            let args = self.args.text().trim();
            let args = if args.is_empty() {
                Vec::new()
            } else {
                serde_json::from_str(args).ok()?
            };
            Some(api::Endpoint::Stdio {
                command: address.into(),
                args,
            })
        }
    }

    fn key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Tab => self.field = (self.field + 1) % self.field_count(),
            KeyCode::BackTab => {
                self.field = (self.field + self.field_count() - 1) % self.field_count()
            }
            KeyCode::Char('t' | 'T')
                if key.modifiers == KeyModifiers::CONTROL && self.original.is_none() =>
            {
                self.http = !self.http;
                self.field = self.field.min(self.field_count() - 1);
            }
            _ if self.name_locked() => {}
            _ if super::super::keys::apply_buffer_edit_key(self.buffer(), key) => {}
            KeyCode::Char(ch)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.buffer().insert_str(ch.encode_utf8(&mut [0; 4]));
            }
            _ => {}
        }
    }
}

fn prepare_endpoint(
    form: &ServerForm,
    config: &api::Config,
    rows: &[api::Server],
) -> Option<Confirmation> {
    let name = form.name.text().trim();
    let exists = rows.iter().any(|row| row.name == name);
    let after = form.endpoint()?;
    let (label, edit) = if let Some(before) = &form.original {
        if !exists || &after == before || config.endpoint(name).as_ref() != Some(before) {
            return None;
        }
        (
            "tui.dsh_mcp_confirm_edit",
            api::Edit::Endpoint {
                before: before.clone(),
                after,
            },
        )
    } else {
        if !api::valid_name(name) || exists || config.contains(name) {
            return None;
        }
        ("tui.dsh_mcp_confirm_add", api::Edit::Add(after))
    };
    Some(Confirmation {
        name: name.to_owned(),
        label,
        action: config.edit(name.to_owned(), edit)?,
    })
}

impl State {
    fn rows(&self) -> Option<&[api::Server]> {
        match &self.stream {
            Some(api::Frame::Roster(rows)) => Some(rows),
            _ => None,
        }
    }

    fn frame(&mut self, frame: api::Frame) {
        if matches!(frame, api::Frame::Ended)
            && matches!(
                self.stream,
                Some(api::Frame::Unavailable | api::Frame::Failed)
            )
        {
            return;
        }
        self.stream = Some(frame);
        let Some(dialog) = &self.dialog else { return };
        let invalid = dialog
            .confirmation
            .as_ref()
            .is_some_and(|action| !self.confirmation_valid(action));
        let rows = match &self.stream {
            Some(api::Frame::Roster(rows)) => rows.as_slice(),
            _ => &[],
        };
        if let Some(dialog) = &mut self.dialog {
            if !rows
                .iter()
                .any(|r| Some(&r.name) == dialog.selected.as_ref())
            {
                dialog.selected = rows.first().map(|row| row.name.clone());
            }
            if invalid {
                dialog.confirmation = None;
                dialog.notice = Some(UiMessage::new("tui.dsh_mcp_target_changed"));
            }
        }
    }

    pub(super) fn disconnected(&mut self) {
        self.stream = None;
        if let Some(dialog) = &mut self.dialog {
            dialog.confirmation = None;
            dialog.credential = None;
            dialog.config = None;
            dialog.pending = false;
            dialog.notice = Some(UiMessage::new("tui.dsh_mcp_reload"));
        }
    }

    fn move_row(&mut self, delta: isize) {
        let Some(rows) = self.rows() else { return };
        let Some(dialog) = &self.dialog else { return };
        let row = rows
            .iter()
            .position(|row| Some(&row.name) == dialog.selected.as_ref())
            .unwrap_or(0);
        let index = row
            .saturating_add_signed(delta)
            .min(rows.len().saturating_sub(1));
        let selected = rows.get(index).map(|row| row.name.clone());
        if let Some(dialog) = &mut self.dialog {
            dialog.selected = selected;
        }
    }
}

impl DshState {
    fn request_mcp(&mut self, action: api::Action) {
        let Some(dialog) = &mut self.mcp.dialog else {
            return;
        };
        self.mcp.request = self.mcp.request.wrapping_add(1);
        let request = self.mcp.request;
        let generation = self.generation;
        dialog.pending = true;
        dialog.notice = None;
        let client = self.client.clone();
        let events = self.events.clone();
        std::thread::spawn(move || {
            let result = action.execute(&client);
            let _ = events.send(DshEvent::Reply(TaskReply::Mcp {
                generation,
                request,
                result,
            }));
        });
    }
}

impl App {
    pub(super) fn open_dsh_mcp(&mut self) {
        let Some(dsh) = self.dsh.as_mut().filter(|dsh| dsh.connected) else {
            self.flash_message(UiMessage::new("tui.dsh_connecting"));
            return;
        };
        let selected = dsh
            .mcp
            .rows()
            .and_then(|rows| rows.first())
            .map(|row| row.name.clone());
        dsh.mcp.dialog = Some(Dialog {
            selected,
            ..Dialog::default()
        });
        dsh.request_mcp(api::Action::Load);
    }

    pub(in crate::tui) fn dsh_mcp_open(&self) -> bool {
        self.dsh
            .as_ref()
            .is_some_and(|dsh| dsh.mcp.dialog.is_some())
    }

    pub(super) fn dsh_mcp_frame(&mut self, frame: api::Frame) {
        if let Some(dsh) = &mut self.dsh {
            dsh.mcp.frame(frame);
        }
    }

    pub(super) fn dsh_mcp_reply(
        &mut self,
        generation: u64,
        request: u64,
        result: Result<api::Reply, DshApiError>,
    ) {
        let Some(dialog) = self
            .dsh
            .as_mut()
            .filter(|dsh| {
                dsh.connected && dsh.generation == generation && dsh.mcp.request == request
            })
            .and_then(|dsh| dsh.mcp.dialog.as_mut())
            .filter(|dialog| dialog.pending)
        else {
            return;
        };
        dialog.pending = false;
        let notice = match result {
            Ok(api::Reply::Loaded(config)) => {
                dialog.config = config;
                return;
            }
            Ok(api::Reply::Edited(config)) => {
                dialog.form = None;
                dialog.advanced = None;
                dialog.config = Some(config);
                UiMessage::new("tui.dsh_settings_saved")
            }
            Ok(api::Reply::CredentialSaved) => {
                dialog.credential = None;
                UiMessage::new("tui.dsh_settings_saved")
            }
            Ok(api::Reply::Restarted) => UiMessage::new("tui.dsh_mcp_restarted"),
            Ok(api::Reply::Probed(report)) => probe_notice(report),
            Err(error) => {
                dialog.config = None;
                dialog.credential = None;
                UiMessage::new(match error.code.as_str() {
                    "settings/conflict" => "tui.dsh_settings_conflict",
                    "settings/rejected" => "tui.dsh_settings_rejected",
                    _ => "tui.dsh_mcp_attempt_failed",
                })
            }
        };
        dialog.notice = Some(notice);
    }

    pub(in crate::tui) fn paste_dsh_mcp(&mut self, text: &str) {
        let Some(dialog) = self
            .dsh
            .as_mut()
            .and_then(|dsh| dsh.mcp.dialog.as_mut())
            .filter(|dialog| !dialog.pending && dialog.confirmation.is_none())
        else {
            return;
        };
        if let Some(form) = &mut dialog.advanced {
            form.paste(text);
        } else if let Some(form) = &mut dialog.credential {
            form.paste(text);
        } else if let Some(add) = &mut dialog.form
            && !add.name_locked()
            && !text.chars().any(char::is_control)
        {
            add.buffer().insert_str(text);
        }
    }
}

fn probe_notice(report: api::Probe) -> UiMessage {
    if !report.close_confirmed || report.cleanup_error.is_some() {
        return UiMessage::new("tui.dsh_mcp_probe_cleanup");
    }
    if report.ok {
        return UiMessage::new(if report.truncated {
            "tui.dsh_mcp_probe_truncated"
        } else {
            "tui.dsh_mcp_probe_ok"
        })
        .arg("count", report.tool_names.len());
    }
    UiMessage::new(if report.stage.as_deref() == Some("list") {
        "tui.dsh_mcp_probe_list"
    } else {
        "tui.dsh_mcp_probe_connect"
    })
}

impl State {
    fn selection_action(&self, key: KeyCode) -> Option<Confirmation> {
        let dialog = self.dialog.as_ref()?;
        let row = self
            .rows()?
            .iter()
            .find(|row| row.configured && Some(&row.name) == dialog.selected.as_ref())?;
        let (label, action) = match key {
            KeyCode::Char('p' | 'P') => (
                "mcp_settings.confirm_test",
                api::Action::Probe(row.name.clone()),
            ),
            KeyCode::Char('r' | 'R') => (
                "tui.dsh_mcp_confirm_restart",
                api::Action::Restart(row.name.clone()),
            ),
            KeyCode::Char(' ') => {
                let config = dialog.config.as_ref()?;
                let enabled = !config.enabled(&row.name)?;
                let label = if enabled {
                    "tui.dsh_mcp_confirm_enable"
                } else {
                    "tui.dsh_mcp_confirm_disable"
                };
                (
                    label,
                    config.edit(row.name.clone(), api::Edit::Enabled(enabled))?,
                )
            }
            KeyCode::Char('d' | 'D') => {
                let config = dialog
                    .config
                    .as_ref()
                    .filter(|config| config.removable(&row.name))?;
                (
                    "mcp_settings.confirm_delete",
                    config.edit(row.name.clone(), api::Edit::Remove)?,
                )
            }
            _ => return None,
        };
        Some(Confirmation {
            name: row.name.clone(),
            label,
            action,
        })
    }

    fn confirmation_valid(&self, confirmation: &Confirmation) -> bool {
        if matches!(confirmation.action, api::Action::Credential { .. }) {
            return true;
        }
        self.rows().is_some_and(|rows| {
            let exists = rows
                .iter()
                .any(|row| row.name == confirmation.name && row.configured);
            match confirmation.action {
                api::Action::Edit {
                    edit: api::Edit::Add(_),
                    ..
                } => !exists,
                _ => exists,
            }
        })
    }

    fn key(&mut self, key: KeyEvent) -> Option<api::Action> {
        let dialog = self.dialog.as_mut()?;
        if key.code == KeyCode::Esc {
            if dialog.confirmation.take().is_none()
                && dialog.form.take().is_none()
                && dialog.advanced.take().is_none()
                && dialog.credential.take().is_none()
            {
                self.dialog = None;
            }
            return None;
        }
        if dialog.pending {
            return None;
        }
        if key.modifiers == KeyModifiers::CONTROL && matches!(key.code, KeyCode::Char('r' | 'R')) {
            dialog.confirmation = None;
            return Some(api::Action::Load);
        }
        if let Some(confirmation) = dialog.confirmation.take() {
            if key.code == KeyCode::Enter {
                if self.confirmation_valid(&confirmation) {
                    return Some(confirmation.action);
                }
                if let Some(dialog) = &mut self.dialog {
                    dialog.notice = Some(UiMessage::new("tui.dsh_mcp_target_changed"));
                }
            } else {
                dialog.confirmation = Some(confirmation);
            }
            return None;
        }
        if dialog.advanced.is_some() {
            self.edit_advanced(key);
            return None;
        }
        if dialog.credential.is_some() {
            self.edit_credential(key);
            return None;
        }
        if dialog.form.is_some() {
            self.edit_form(key);
            return None;
        }
        self.list_key(key);
        None
    }

    fn list_key(&mut self, key: KeyEvent) {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return;
        }
        let Some(dialog) = self.dialog.as_mut() else {
            return;
        };
        match key.code {
            KeyCode::Up => self.move_row(-1),
            KeyCode::Down => self.move_row(1),
            KeyCode::PageUp => self.move_row(-8),
            KeyCode::PageDown => self.move_row(8),
            KeyCode::Char('e' | 'E') => self.begin_existing(),
            KeyCode::Char('x' | 'X') => self.begin_advanced(),
            KeyCode::Char('c' | 'C')
                if dialog.config.as_ref().is_some_and(api::Config::writable) =>
            {
                dialog.credential = Some(advanced::CredentialForm::default());
                dialog.notice = None;
            }
            KeyCode::Char('a' | 'A')
                if matches!(self.stream, Some(api::Frame::Roster(_)))
                    && dialog.config.as_ref().is_some_and(api::Config::writable) =>
            {
                dialog.form = Some(ServerForm::default());
                dialog.notice = None;
            }
            code => {
                let confirmation = self.selection_action(code);
                if let Some(dialog) = &mut self.dialog
                    && confirmation.is_some()
                {
                    dialog.notice = None;
                    dialog.confirmation = confirmation;
                }
            }
        }
    }

    fn begin_existing(&mut self) {
        let Some(row) = self.selected_server() else {
            return;
        };
        let Some(dialog) = &self.dialog else { return };
        let Some(config) = dialog.config.as_ref().filter(|config| config.writable()) else {
            return;
        };
        let Some(endpoint) = config.endpoint(&row.name) else {
            return;
        };
        let form = ServerForm::for_existing(&row.name, endpoint);
        if let Some(dialog) = &mut self.dialog {
            dialog.form = Some(form);
            dialog.notice = None;
        }
    }

    fn selected_server(&self) -> Option<&api::Server> {
        let name = self.dialog.as_ref()?.selected.as_ref()?;
        self.rows()?
            .iter()
            .find(|row| row.configured && &row.name == name)
    }

    fn edit_form(&mut self, key: KeyEvent) {
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        let Some(add) = &mut dialog.form else { return };
        if key.code != KeyCode::Enter {
            add.key(key);
            return;
        }
        let rows = match &self.stream {
            Some(api::Frame::Roster(rows)) => rows.as_slice(),
            _ => return,
        };
        dialog.confirmation = dialog
            .config
            .as_ref()
            .and_then(|config| prepare_endpoint(add, config, rows));
        dialog.notice = dialog.confirmation.is_none().then(|| {
            UiMessage::new(if add.original.is_some() {
                "tui.dsh_mcp_invalid_edit"
            } else {
                "tui.dsh_mcp_invalid_add"
            })
        });
    }
}

impl App {
    pub(in crate::tui) fn dsh_mcp_key(&mut self, key: KeyEvent) -> bool {
        let Some(dsh) = &mut self.dsh else {
            return false;
        };
        if dsh.mcp.dialog.is_none() {
            return false;
        }
        if !dsh.connected && key.code != KeyCode::Esc {
            return true;
        }
        if let Some(action) = dsh.mcp.key(key) {
            dsh.request_mcp(action);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(name: &str) -> api::Server {
        api::Server {
            name: name.into(),
            configured: true,
            status: api::Status::Disabled,
        }
    }

    #[test]
    fn asynchronous_roster_change_cannot_redirect_a_confirmed_mcp_operation() {
        let mut state = State {
            dialog: Some(Dialog::default()),
            ..Default::default()
        };
        state.frame(api::Frame::Roster(vec![server("original")]));
        assert!(state.key(KeyCode::Char('p').into()).is_none());
        state.frame(api::Frame::Roster(vec![server("replacement")]));
        state.frame(api::Frame::Roster(vec![
            server("replacement"),
            server("original"),
        ]));
        assert!(state.key(KeyCode::Enter.into()).is_none());
        assert_eq!(
            state.dialog.unwrap().selected.as_deref(),
            Some("replacement")
        );
    }

    #[test]
    fn an_unavailable_mcp_stream_is_distinct_from_an_empty_roster() {
        let mut state = State::default();
        state.frame(api::Frame::Unavailable);
        state.frame(api::Frame::Ended);
        assert!(matches!(state.stream, Some(api::Frame::Unavailable)));
        state.frame(api::Frame::Roster(Vec::new()));
        assert!(state.rows().unwrap().is_empty());
    }
}
