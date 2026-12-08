use super::*;
use crate::tui::popup::{truncate_display_width, wrap_dialog_line};
use ratatui::text::Line;

pub(super) struct AdvancedForm {
    name: String,
    revision: u64,
    http: bool,
    field: usize,
    value: InputBuffer,
}

impl AdvancedForm {
    fn new(name: String, config: &api::Config, http: bool) -> Self {
        let mut form = Self {
            name,
            revision: config.revision(),
            http,
            field: 0,
            value: InputBuffer::new(Vec::new()),
        };
        form.load(config);
        form
    }

    fn options(&self) -> Vec<api::Field> {
        api::Field::available(self.http)
    }

    fn field(&self) -> api::Field {
        self.options()[self.field]
    }

    fn load(&mut self, config: &api::Config) {
        self.value = InputBuffer::new(Vec::new());
        let field = self.field();
        if !field.is_map()
            && let Some(value) = config.advanced_value(&self.name, field)
        {
            self.value.insert_str(&value.to_string());
        }
    }

    pub(super) fn paste(&mut self, text: &str) {
        if !text.chars().any(char::is_control) {
            self.value.insert_str(text);
        }
    }

    pub(super) fn rows(&self, locale: LocaleContext, width: usize) -> Vec<Line<'static>> {
        let mut rows = vec![Line::raw(self.name.clone())];
        rows.extend(
            self.options()
                .into_iter()
                .enumerate()
                .map(|(index, field)| {
                    Line::raw(format!(
                        "{}{}",
                        if index == self.field { "› " } else { "  " },
                        locale.text(field_label(field))
                    ))
                }),
        );
        let hint = if self.field().is_map() {
            "tui.dsh_mcp_advanced_map"
        } else {
            "tui.dsh_mcp_advanced_value"
        };
        let hint = if self.field().is_map() {
            locale.render(&UiMessage::new(hint).arg("syntax", "${credential:name}"))
        } else {
            locale.text(hint).to_owned()
        };
        rows.extend(wrap_dialog_line(Line::raw(hint), width));
        rows.push(Line::raw(truncate_display_width(
            &format!("› {}▏", self.value.text()),
            width,
        )));
        rows
    }
}

fn field_label(field: api::Field) -> &'static str {
    match field {
        api::Field::Cwd => "tui.dsh_mcp_adv_cwd",
        api::Field::Env => "tui.dsh_mcp_adv_env",
        api::Field::Headers => "tui.dsh_mcp_adv_headers",
        api::Field::StartupTimeout => "tui.dsh_mcp_adv_startup",
        api::Field::ToolTimeout => "tui.dsh_mcp_adv_tool",
        api::Field::CloseTimeout => "tui.dsh_mcp_adv_close",
        api::Field::Reconnect => "tui.dsh_mcp_adv_reconnect",
    }
}

#[derive(Default)]
pub(super) struct CredentialForm {
    reference: InputBuffer,
    secret: InputBuffer,
    secret_focused: bool,
}

impl CredentialForm {
    fn buffer(&mut self) -> &mut InputBuffer {
        if self.secret_focused {
            &mut self.secret
        } else {
            &mut self.reference
        }
    }

    pub(super) fn paste(&mut self, text: &str) {
        if !text.chars().any(char::is_control) {
            self.buffer().insert_str(text);
        }
    }

    pub(super) fn rows(&self, locale: LocaleContext, width: usize) -> Vec<Line<'static>> {
        [
            (
                locale.text("tui.dsh_mcp_credential_ref"),
                self.reference.text().to_owned(),
                !self.secret_focused,
            ),
            (
                locale.text("tui.dsh_mcp_credential_secret"),
                "•".repeat(self.secret.text().chars().count().min(12)),
                self.secret_focused,
            ),
        ]
        .into_iter()
        .map(|(label, value, selected)| {
            let text = format!("{}{label}  {value}", if selected { "› " } else { "  " });
            Line::raw(truncate_display_width(&text, width))
        })
        .collect()
    }
}

impl State {
    pub(super) fn begin_advanced(&mut self) {
        let Some(name) = self.selected_server().map(|row| row.name.clone()) else {
            return;
        };
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        let Some(config) = dialog.config.as_ref().filter(|config| config.writable()) else {
            return;
        };
        let Some(endpoint) = config.endpoint(&name) else {
            return;
        };
        let http = matches!(endpoint, api::Endpoint::Http { .. });
        dialog.advanced = Some(AdvancedForm::new(name, config, http));
        dialog.notice = None;
    }

    pub(super) fn edit_advanced(&mut self, key: KeyEvent) {
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        let (Some(form), Some(config)) = (&mut dialog.advanced, &dialog.config) else {
            return;
        };
        match key.code {
            KeyCode::Tab | KeyCode::BackTab => {
                let len = form.options().len();
                let amount = if key.code == KeyCode::Tab { 1 } else { len - 1 };
                form.field = (form.field + amount) % len;
                form.load(config);
            }
            KeyCode::Enter => {
                let field = form.field();
                let text = form.value.text().trim();
                let value = serde_json::from_str(text).ok();
                let action = value.and_then(|value| {
                    config.advanced_edit(&form.name, form.revision, field, value)
                });
                dialog.confirmation = action.map(|action| Confirmation {
                    name: form.name.clone(),
                    label: field_label(field),
                    action,
                });
                dialog.notice = dialog.confirmation.is_none().then(|| {
                    UiMessage::new(if form.revision != config.revision() {
                        "tui.dsh_settings_conflict"
                    } else {
                        "tui.dsh_mcp_advanced_invalid"
                    })
                });
            }
            _ => edit_buffer(&mut form.value, key),
        }
    }

    pub(super) fn edit_credential(&mut self, key: KeyEvent) {
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        let Some(form) = &mut dialog.credential else {
            return;
        };
        match key.code {
            KeyCode::Tab | KeyCode::BackTab => form.secret_focused = !form.secret_focused,
            KeyCode::Enter => {
                let reference = form.reference.text().trim();
                if reference.is_empty() || form.secret.text().is_empty() {
                    dialog.notice = Some(UiMessage::new("tui.dsh_mcp_credential_invalid"));
                    return;
                }
                dialog.confirmation = Some(Confirmation {
                    name: reference.to_owned(),
                    label: "tui.dsh_mcp_credential_save",
                    action: api::Action::Credential {
                        reference: reference.to_owned(),
                        value: form.secret.text().to_owned(),
                    },
                });
            }
            _ => edit_buffer(form.buffer(), key),
        }
    }
}

fn edit_buffer(buffer: &mut InputBuffer, key: KeyEvent) {
    if super::super::super::keys::apply_buffer_edit_key(buffer, key) {
        return;
    }
    if let KeyCode::Char(ch) = key.code
        && !ch.is_control()
        && !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
    {
        buffer.insert_str(ch.encode_utf8(&mut [0; 4]));
    }
}
