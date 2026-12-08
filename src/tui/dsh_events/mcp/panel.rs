use super::*;
use crate::tui::popup::{
    DialogSize, fit_display_width, paint_dialog, selected_window_start, truncate_display_width,
    wrap_dialog_line,
};

impl App {
    pub(in crate::tui) fn draw_dsh_mcp(&mut self, frame: &mut Frame, area: Rect) {
        if self.pending_ask_user.is_some() || self.pending_permission.is_some() {
            return;
        }
        let Some(dsh) = self.dsh.as_ref() else { return };
        let Some(dialog) = dsh.mcp.dialog.as_ref() else {
            return;
        };
        let locale = self.locale;
        let size = DialogSize::Detail;
        let width = size.inner_width(area);
        let mut head = vec![Line::raw(locale.text("tui.dsh_mcp_host_scope"))];
        let (rows, selected) = if let Some(action) = &dialog.confirmation {
            let text = [action.name.clone(), locale.text(action.label).to_owned()];
            (
                text.into_iter()
                    .flat_map(|text| wrap_dialog_line(Line::raw(text), width))
                    .collect(),
                0,
            )
        } else if let Some(form) = &dialog.advanced {
            let rows = form.rows(locale, width);
            let cursor = rows.len().saturating_sub(1);
            (rows, cursor)
        } else if let Some(form) = &dialog.credential {
            (form.rows(locale, width), 0)
        } else if let Some(add) = &dialog.form {
            (add.rows(locale, width), add.field + 1)
        } else {
            dsh.mcp.list_rows(dsh.connected, locale, width)
        };
        if dialog.pending {
            head.push(Line::raw(locale.text("tui.workbench_loading")));
        } else if let Some(notice) = &dialog.notice {
            head.extend(wrap_dialog_line(Line::raw(locale.render(notice)), width));
        }
        let key = if dialog.confirmation.is_some() {
            "tui.dsh_mcp_confirm_keys"
        } else if dialog.advanced.is_some() || dialog.credential.is_some() {
            "tui.dsh_mcp_edit_keys"
        } else if let Some(form) = &dialog.form {
            if form.original.is_some() {
                "tui.dsh_mcp_edit_keys"
            } else {
                "tui.dsh_mcp_add_keys"
            }
        } else {
            "tui.dsh_mcp_keys"
        };
        let footer = wrap_dialog_line(
            Line::styled(locale.text(key), theme::style(theme::Role::Dim)),
            width,
        );
        let layout = size.layout(area, head.len(), rows.len(), footer.len());
        let first = selected_window_start(selected, rows.len(), usize::from(layout.body.height));
        paint_dialog(frame, layout.outer, locale.text("tui.dsh_mcp_title"), false);
        self.layout.modal(layout.outer);
        frame.render_widget(Paragraph::new(head), layout.head);
        let visible = rows
            .into_iter()
            .skip(first)
            .take(usize::from(layout.body.height))
            .collect::<Vec<_>>();
        frame.render_widget(Paragraph::new(visible), layout.body);
        frame.render_widget(Paragraph::new(footer), layout.footer);
    }

    pub(in crate::tui) fn dsh_mcp_mouse(&mut self, mouse: MouseEvent) -> bool {
        if self.pending_ask_user.is_some()
            || self.pending_permission.is_some()
            || !self.dsh_mcp_open()
        {
            return false;
        }
        let point = (mouse.column, mouse.row);
        if mouse.kind == MouseEventKind::Moved {
            self.layout.pointer = Some(point);
        }
        let code = match mouse.kind {
            MouseEventKind::Down(MouseButton::Left)
                if self.layout.close.get().contains(point.into()) =>
            {
                KeyCode::Esc
            }
            MouseEventKind::ScrollUp => KeyCode::Up,
            MouseEventKind::ScrollDown => KeyCode::Down,
            _ => return true,
        };
        self.dsh_mcp_key(code.into())
    }
}

impl State {
    fn list_rows(
        &self,
        connected: bool,
        locale: LocaleContext,
        width: usize,
    ) -> (Vec<Line<'static>>, usize) {
        let status = match (&self.stream, connected) {
            (_, false) => Some("tui.dsh_connecting"),
            (None, true) => Some("tui.workbench_loading"),
            (Some(api::Frame::Unavailable), true) => Some("tui.dsh_mcp_unavailable"),
            (Some(api::Frame::Failed | api::Frame::Ended), true) => {
                Some("tui.dsh_mcp_stream_failed")
            }
            (Some(api::Frame::Roster(rows)), true) if rows.is_empty() => Some("mcp_settings.empty"),
            _ => None,
        };
        if let Some(key) = status {
            return (wrap_dialog_line(Line::raw(locale.text(key)), width), 0);
        }
        let selected = self
            .dialog
            .as_ref()
            .and_then(|dialog| dialog.selected.as_deref());
        let rows = self.rows().unwrap_or_default();
        let active = rows
            .iter()
            .position(|row| Some(row.name.as_str()) == selected);
        let lines = rows
            .iter()
            .enumerate()
            .map(|(index, row)| {
                let selected = active == Some(index);
                let name = format!("{}{}", if selected { "› " } else { "  " }, clean(&row.name));
                let left_width = width / 2;
                let status = if row.configured {
                    state_text(&row.status, locale)
                } else {
                    locale.text("tui.dsh_mcp_removed_status").to_owned()
                };
                let text = format!(
                    "{}{}",
                    fit_display_width(&truncate_display_width(&name, left_width), left_width),
                    truncate_display_width(&status, width - left_width)
                );
                Line::styled(
                    text,
                    if selected {
                        theme::style(theme::Role::Selected)
                    } else {
                        Style::default()
                    },
                )
            })
            .collect();
        (lines, active.unwrap_or(0))
    }
}

impl ServerForm {
    fn rows(&self, locale: LocaleContext, width: usize) -> Vec<Line<'static>> {
        let transport = if self.http {
            "mcp_settings.http"
        } else {
            "mcp_settings.stdio"
        };
        let entry = if self.http {
            "mcp_settings.url"
        } else {
            "mcp_settings.command"
        };
        let inputs = [
            ("mcp_settings.name", &self.name),
            (entry, &self.address),
            ("tui.dsh_mcp_args", &self.args),
        ];
        let mut rows = vec![Line::raw(truncate_display_width(
            locale.text(transport),
            width,
        ))];
        rows.extend(inputs.into_iter().take(self.field_count()).enumerate().map(
            |(index, (label, buffer))| {
                let selected = index == self.field;
                let editable = selected && !self.name_locked();
                let mut value = clean(buffer.text());
                if editable
                    && let Some((before, after)) = buffer.text().split_at_checked(buffer.cursor())
                {
                    value = format!("{}▏{}", clean(before), clean(after));
                }
                let text = format!(
                    "{}{}  {value}",
                    if selected { "› " } else { "  " },
                    locale.text(label)
                );
                Line::raw(truncate_display_width(&text, width))
            },
        ));
        rows
    }
}

fn clean(text: &str) -> String {
    text.chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

fn state_text(status: &api::Status, locale: LocaleContext) -> String {
    let key = match status {
        api::Status::Connected { tool_count } => {
            return locale
                .render(&UiMessage::new("tui.dsh_mcp_connected").arg("count", *tool_count));
        }
        api::Status::Disabled => "mcp_settings.disabled",
        api::Status::WaitingCredentials => "tui.dsh_mcp_waiting_credential",
        api::Status::Connecting => "tui.dsh_connecting",
        api::Status::Reconnecting => "tui.dsh_reconnecting",
        api::Status::Failed => "tui.dsh_mcp_failed_status",
        api::Status::Closed => "tui.dsh_mcp_closed_status",
        api::Status::Unknown => "tui.dsh_mcp_unknown_status",
    };
    locale.text(key).into()
}
