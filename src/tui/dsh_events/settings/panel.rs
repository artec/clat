use super::*;
use crate::tui::popup::{
    DialogSize, fit_display_width, paint_dialog, selected_window_start, truncate_display_width,
    wrap_dialog_line,
};
use ratatui::{
    layout::Rect,
    style::Style,
    text::{Line, Span},
    widgets::Paragraph,
};

impl App {
    pub(in crate::tui) fn draw_dsh_settings(&mut self, frame: &mut Frame, area: Rect) {
        if self.pending_ask_user.is_some() || self.pending_permission.is_some() {
            return;
        }
        let Some(dsh) = self.dsh.as_mut() else { return };
        let Some(panel) = dsh.settings.as_mut() else {
            return;
        };
        let locale = self.locale;
        let size = DialogSize::Detail;
        let width = size.inner_width(area);
        let (head, rows) = panel.content(locale, width);
        let mut footer = Vec::new();
        let notice = if !dsh.connected || panel.generation != dsh.generation {
            Some("tui.dsh_settings_failed")
        } else if panel.pending {
            Some("tui.workbench_loading")
        } else {
            panel.notice
        };
        if let Some(notice) = notice {
            footer.extend(wrap_dialog_line(Line::raw(locale.text(notice)), width));
        }
        let key = panel.key_hint();
        footer.extend(wrap_dialog_line(
            Line::styled(locale.text(key), theme::style(theme::Role::Dim)),
            width,
        ));
        let layout = size.layout(area, head.len(), rows.len(), footer.len());
        let first = if let Some(candidates) = &panel.candidates {
            selected_window_start(
                candidates.selected,
                rows.len(),
                usize::from(layout.body.height),
            )
        } else if panel.is_editing() {
            0
        } else {
            selected_window_start(panel.selected, rows.len(), usize::from(layout.body.height))
        };
        let visible_count = rows
            .len()
            .saturating_sub(first)
            .min(usize::from(layout.body.height));
        panel.hit_rows = (!panel.is_editing() && !panel.pending && visible_count > 0).then_some((
            Rect {
                height: visible_count as u16,
                ..layout.body
            },
            first,
        ));
        let title = match panel.scope {
            Scope::Models => "tui.dsh_host_models_title",
            Scope::Web => "tui.dsh_web_title",
            Scope::All => "tui.dsh_host_settings_title",
        };
        paint_dialog(frame, layout.outer, locale.text(title), false);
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

    pub(in crate::tui) fn dsh_settings_mouse(&mut self, mouse: MouseEvent) -> bool {
        if self.pending_ask_user.is_some()
            || self.pending_permission.is_some()
            || !self.dsh_settings_open()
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
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some(panel) = self.dsh.as_mut().and_then(|dsh| dsh.settings.as_mut())
                    && !panel.is_editing()
                    && !panel.pending
                    && let Some((area, start)) = panel.hit_rows
                    && area.contains(point.into())
                {
                    panel.selected = start + usize::from(mouse.row - area.y);
                }
                return true;
            }
            MouseEventKind::ScrollUp => KeyCode::Up,
            MouseEventKind::ScrollDown => KeyCode::Down,
            _ => return true,
        };
        self.dsh_settings_key(KeyEvent::from(code))
    }
}

impl Panel {
    fn key_hint(&self) -> &'static str {
        if self.candidates.is_some() {
            "tui.dsh_model_discovery_keys"
        } else if let Some(form) = &self.provider {
            form.key_hint()
        } else if self
            .draft
            .as_ref()
            .is_some_and(|draft| draft.model_list_base.is_some())
        {
            "tui.dsh_models_edit_keys"
        } else if self.is_editing() {
            "tui.dsh_settings_edit_keys"
        } else if self.scope == Scope::Models {
            "tui.dsh_host_models_keys"
        } else {
            "tui.dsh_settings_keys"
        }
    }

    fn is_editing(&self) -> bool {
        self.draft.is_some()
            || self.credential.is_some()
            || self.provider.is_some()
            || self.candidates.is_some()
    }

    fn content(
        &self,
        locale: LocaleContext,
        width: usize,
    ) -> (Vec<Line<'static>>, Vec<Line<'static>>) {
        let mut head = vec![Line::raw(locale.text("tui.dsh_settings_host_scope"))];
        if self.snapshot.as_ref().is_some_and(|view| !view.writable) {
            head.push(Line::raw(locale.text("tui.dsh_settings_read_only")));
        }
        if self.providers.incomplete
            && (matches!(self.scope, Scope::Models | Scope::Web)
                || self
                    .section()
                    .is_some_and(|s| self.providers.sections().any(|ns| ns == s.ns)))
        {
            head.push(Line::raw(
                locale.text("tui.dsh_settings_provider_incomplete"),
            ));
        }
        if let Some(candidates) = &self.candidates {
            head.push(Line::raw(locale.text("tui.dsh_model_discovery_title")));
            return (head, candidates.rows(width));
        }
        if let Some(form) = &self.provider {
            head.push(Line::raw(locale.text("tui.dsh_provider_add")));
            return (head, form.rows(locale, width));
        }
        if let Some(section) = self.section() {
            head.push(Line::styled(
                truncate_display_width(web::section_label(&section.ns, locale), width),
                theme::style(theme::Role::Bold),
            ));
            return (head, self.section_rows(section, locale, width));
        }
        if self.scope == Scope::Web
            && self
                .snapshot
                .as_ref()
                .is_some_and(|view| view.namespaces.is_empty())
        {
            head.push(Line::raw(locale.text("tui.dsh_web_unavailable")));
        }
        let rows = self
            .snapshot
            .iter()
            .flat_map(|view| &view.namespaces)
            .enumerate()
            .map(|(index, section)| {
                row(
                    web::section_label(&section.ns, locale),
                    "",
                    width,
                    index == self.selected,
                )
            })
            .collect();
        (head, rows)
    }

    fn section_rows(
        &self,
        section: &api::Namespace,
        locale: LocaleContext,
        width: usize,
    ) -> Vec<Line<'static>> {
        if let Some(edit) = &self.credential {
            return credential_editor(edit, locale, width);
        }
        let fields = self.fields(section);
        if let Some(draft) = &self.draft {
            let field = fields
                .iter()
                .find(|f| f.path == draft.path && f.secret.is_none());
            return self.draft_rows(draft, field, locale, width);
        }
        let credentials = self.providers.rows(section);
        let count = credentials.len();
        let mut rows = credentials
            .into_iter()
            .enumerate()
            .map(|(index, credential)| {
                let key = match credential.status {
                    Some(status) if !status.writable => "tui.dsh_settings_read_only",
                    Some(status) if status.configured => "tui.dsh_settings_credential_set",
                    Some(_) => "tui.dsh_settings_credential_unset",
                    None => "tui.dsh_settings_credential_unknown",
                };
                row(
                    &format!("{}  {}", credential.provider, credential.reference),
                    locale.text(key),
                    width,
                    index == self.selected,
                )
            })
            .collect::<Vec<_>>();
        rows.extend(fields.iter().enumerate().map(|(index, field)| {
            row(
                &field_label(&field.path, &section.ns, locale),
                &self.setting_text(section, field, locale),
                width,
                index + count == self.selected,
            )
        }));
        rows
    }

    fn draft_rows(
        &self,
        draft: &Draft,
        field: Option<&api::Field>,
        locale: LocaleContext,
        width: usize,
    ) -> Vec<Line<'static>> {
        let Some(field) = field else {
            return vec![Line::raw(locale.text("tui.dsh_settings_field_missing"))];
        };
        let label = field_label(
            &field.path,
            self.namespace.as_deref().unwrap_or_default(),
            locale,
        );
        if draft.model_list_base.is_some()
            && let Change::Scalar(buffer) = &draft.change
        {
            return model_list_editor(label, buffer, locale, width);
        }
        let value = match &draft.change {
            Change::Scalar(buffer) => {
                let mut text = buffer.text().to_owned();
                text.insert(buffer.cursor(), '▏');
                text
            }
            Change::Preset(id) => self.presets.iter().find(|p| &p.id == id).map_or_else(
                || id.clone(),
                |preset| match &preset.name {
                    Some(name) if name != id => format!("↑/↓  {name}  ({id})"),
                    _ => format!("↑/↓  {id}"),
                },
            ),
            Change::WebChoice(id) => {
                let Some(control) = self
                    .section()
                    .and_then(|section| self.web_control(section, field))
                else {
                    return Vec::new();
                };
                format!(
                    "↑/↓  {}",
                    self.web_choice_label(control, id.as_deref(), locale)
                )
            }
            Change::Reset => {
                if let Some(control) = self
                    .section()
                    .and_then(|section| self.web_control(section, field))
                    && self.web_choices(control).is_some()
                {
                    self.web_choice_label(control, field.base.as_str(), locale)
                } else {
                    scalar_text(&field.base)
                }
            }
        };
        let draft_value_key = match draft.change {
            Change::Reset => "tui.dsh_settings_reset_value",
            _ => "tui.dsh_settings_proposed_value",
        };
        [
            label,
            locale.render(&UiMessage::new("tui.dsh_settings_current_value").arg(
                "value",
                self.section().map_or_else(
                    || field_text(field, locale),
                    |section| self.setting_text(section, field, locale),
                ),
            )),
            locale.render(&UiMessage::new(draft_value_key).arg("value", value)),
        ]
        .into_iter()
        .flat_map(|text| wrap_dialog_line(Line::raw(visible(&text)), width))
        .collect()
    }
}

fn model_list_editor(
    label: String,
    buffer: &InputBuffer,
    locale: LocaleContext,
    width: usize,
) -> Vec<Line<'static>> {
    let (before, after) = buffer.text().split_at(buffer.cursor());
    let cursor = theme::style(theme::Role::Selected);
    let wrapped = wrap_dialog_line(
        Line::from(vec![
            Span::raw(visible(before)),
            Span::styled("▏", cursor),
            Span::raw(visible(after)),
        ]),
        width,
    );
    let active = wrapped
        .iter()
        .position(|line| line.spans.iter().any(|span| span.style == cursor))
        .unwrap_or_default();
    let start = active
        .saturating_sub(1)
        .min(wrapped.len().saturating_sub(3));
    let mut lines = wrap_dialog_line(Line::raw(label), width);
    lines.extend(wrap_dialog_line(
        Line::raw(locale.text("tui.dsh_model_list_json")),
        width,
    ));
    lines.extend(wrapped.into_iter().skip(start).take(3));
    lines
}

fn credential_editor(
    edit: &credentials::Edit,
    locale: LocaleContext,
    width: usize,
) -> Vec<Line<'static>> {
    let status = match &edit.replacement {
        Some(value) if !value.is_empty() => "••••••••",
        Some(_) => locale.text("tui.dsh_settings_credential_enter"),
        None => locale.text("tui.dsh_settings_credential_remove"),
    };
    [
        Line::styled(visible(&edit.reference), theme::style(theme::Role::Bold)),
        Line::raw(status),
    ]
    .into_iter()
    .flat_map(|line| wrap_dialog_line(line, width))
    .collect()
}

fn field_label(path: &[String], section: &str, locale: LocaleContext) -> String {
    if let Some(control) = api::web::Field::from_path(section, path) {
        return web::field_label(control, locale).into();
    }
    if section == api::PRESET_NAMESPACE && path == [api::DEFAULT_PRESET] {
        locale.text("tui.dsh_settings_default_preset").into()
    } else {
        path.join(" / ")
    }
}

pub(super) fn field_text(field: &api::Field, locale: LocaleContext) -> String {
    match field.secret {
        Some(true) => locale.text("tui.dsh_settings_credential_set").into(),
        Some(false) => locale.text("tui.dsh_settings_credential_unset").into(),
        None => scalar_text(&field.value),
    }
}

fn visible(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn row(label: &str, value: &str, width: usize, selected: bool) -> Line<'static> {
    use unicode_width::UnicodeWidthStr;
    let value = truncate_display_width(&visible(value), width / 2);
    let divider = usize::from(!value.is_empty());
    let left_width = width.saturating_sub(value.width() + divider);
    let marker = if selected { "› " } else { "  " };
    let left = fit_display_width(&format!("{marker}{}", visible(label)), left_width);
    let style = if selected {
        theme::style(theme::Role::Selected)
    } else {
        Style::default()
    };
    let gap = if divider == 0 { "" } else { " " };
    Line::styled(format!("{left}{gap}{value}"), style)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_editor_never_draws_the_replacement() {
        let edit = credentials::Edit {
            reference: "TEST_HOST_KEY".into(),
            replacement: Some("test-private-value".into()),
        };
        let rows = credential_editor(&edit, LocaleContext::default(), 76);
        let rendered = rows
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(rendered.contains(&edit.reference));
        assert!(!rendered.contains(edit.replacement.as_deref().unwrap()));
    }
}
