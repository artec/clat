use super::*;

impl App {
    pub(in crate::tui) fn draw_settings(&mut self, frame: &mut Frame, area: Rect) {
        if self.pending_ask_user.is_some() || self.pending_permission.is_some() {
            return;
        }
        let Some(mut dialog) = self.settings.take() else {
            return;
        };
        if let Some(edit) = &dialog.edit {
            self.draw_settings_editor(frame, area, &dialog, edit);
        } else {
            self.draw_settings_list(frame, area, &mut dialog);
        }
        self.settings = Some(dialog);
    }

    fn draw_settings_list(&self, frame: &mut Frame, area: Rect, dialog: &mut SettingsDialog) {
        let size = DialogSize::Reference;
        let width = size.inner_width(area);
        let locale = self.locale;
        let matches = dialog.matching(locale);
        dialog.selected = dialog.selected.min(matches.len().saturating_sub(1));
        let rows = self.settings_rows(dialog, &matches, width);
        let helper = if dialog.query.is_empty() && !dialog.searching {
            locale.text("tui.settings_search").to_owned()
        } else {
            format!(
                "/ {}{}",
                dialog.query,
                if dialog.searching { "_" } else { "" }
            )
        };
        let head = Line::raw(truncate_display_width(&helper, width));
        let footer = self.settings_footer(
            matches.get(dialog.selected).copied(),
            dialog.error.as_deref(),
            width,
        );
        let layout = size.layout(area, 1, rows.len(), footer.len());
        let active = rows
            .iter()
            .position(|(index, _)| *index == Some(dialog.selected))
            .unwrap_or(0);
        let first = selected_window_start(active, rows.len(), usize::from(layout.body.height));
        paint_dialog(
            frame,
            layout.outer,
            locale.text("tui.settings_title"),
            false,
        );
        self.layout.modal(layout.outer);
        dialog.hits.clear();
        let visible = rows
            .into_iter()
            .skip(first)
            .take(usize::from(layout.body.height))
            .enumerate()
            .map(|(row, (index, line))| {
                if let Some(index) = index {
                    dialog.hits.push((
                        Rect::new(
                            layout.body.x,
                            layout.body.y + row as u16,
                            layout.body.width,
                            1,
                        ),
                        index,
                    ));
                }
                line
            })
            .collect::<Vec<_>>();
        frame.render_widget(Paragraph::new(head), layout.head);
        frame.render_widget(Paragraph::new(visible), layout.body);
        frame.render_widget(Paragraph::new(footer), layout.footer);
    }

    fn settings_rows(
        &self,
        dialog: &SettingsDialog,
        settings: &[Setting],
        width: usize,
    ) -> Vec<(Option<usize>, Line<'static>)> {
        let locale = self.locale;
        let mut rows = Vec::new();
        let mut group = None;
        for (index, &setting) in settings.iter().enumerate() {
            let heading = setting.group(locale);
            if group != Some(heading) {
                rows.push((
                    None,
                    Line::styled(heading, theme::style(theme::Role::Faint)),
                ));
                group = Some(heading);
            }
            let value = setting.value_label(&self.setting_value(setting, dialog), locale);
            let line = setting_row(
                setting.label(locale),
                &value,
                width,
                index == dialog.selected,
            );
            rows.push((Some(index), line));
        }
        if rows.is_empty() {
            rows.push((None, Line::raw(locale.text("tui.settings_no_results"))));
        }
        rows
    }

    fn settings_footer(
        &self,
        selected: Option<Setting>,
        error: Option<&str>,
        width: usize,
    ) -> Vec<Line<'static>> {
        let locale = self.locale;
        let hint = match (error, selected) {
            (Some(detail), _) => {
                locale.render(&UiMessage::new("common.error").arg("detail", detail))
            }
            (None, Some(setting)) => format!(
                "{} · {}",
                locale.text(setting.scope()),
                locale.text(&format!("tui.settings_{}_note", setting.keys().0))
            ),
            (None, None) => String::new(),
        };
        let lines = wrap_dialog_line(Line::styled(hint, theme::style(theme::Role::Faint)), width);
        let mut rows: Vec<_> = lines.into_iter().take(3).collect();
        rows.extend(wrap_dialog_line(
            Line::raw(locale.text("tui.settings_list_keys")),
            width,
        ));
        rows
    }

    fn draw_settings_editor(
        &self,
        frame: &mut Frame,
        area: Rect,
        dialog: &SettingsDialog,
        edit: &Edit,
    ) {
        let size = DialogSize::Reference;
        let width = size.inner_width(area);
        let locale = self.locale;
        let current = self.setting_value(edit.setting, dialog);
        let candidate = &edit.values[edit.selected];
        let mut head = vec![Line::styled(
            locale.text(edit.setting.scope()),
            theme::style(theme::Role::Faint),
        )];
        if edit.reset {
            let message = UiMessage::new("tui.settings_reset_confirm")
                .arg("current", edit.setting.value_label(&current, locale))
                .arg("default", edit.setting.value_label(candidate, locale));
            head.extend(wrap_dialog_line(Line::raw(locale.render(&message)), width));
        }
        let mut footer = Vec::new();
        if let Some(detail) = &dialog.error {
            let message =
                locale.render(&UiMessage::new("common.error").arg("detail", detail.as_str()));
            footer.extend(
                wrap_dialog_line(Line::raw(message), width)
                    .into_iter()
                    .take(2),
            );
        }
        footer.extend(wrap_dialog_line(
            Line::raw(locale.text("tui.settings_edit_keys")),
            width,
        ));
        let line_count = if edit.reset { 0 } else { edit.values.len() };
        let layout = size.layout(area, head.len(), line_count, footer.len());
        let first =
            selected_window_start(edit.selected, line_count, usize::from(layout.body.height));
        let rows = edit
            .values
            .iter()
            .enumerate()
            .skip(first)
            .take(if edit.reset {
                0
            } else {
                usize::from(layout.body.height)
            })
            .map(|(index, value)| {
                let name = edit.setting.value_label(value, locale);
                let marker = if value == &current { "✓" } else { "" };
                setting_row(&name, marker, width, index == edit.selected)
            })
            .collect::<Vec<_>>();
        paint_dialog(frame, layout.outer, edit.setting.label(locale), false);
        self.layout.modal(layout.outer);
        frame.render_widget(Paragraph::new(head), layout.head);
        frame.render_widget(Paragraph::new(rows), layout.body);
        frame.render_widget(Paragraph::new(footer), layout.footer);
    }

    pub(in crate::tui) fn settings_mouse(&mut self, mouse: MouseEvent) -> bool {
        if self.pending_ask_user.is_some() || self.pending_permission.is_some() {
            return false;
        }
        let Some(dialog) = &mut self.settings else {
            return false;
        };
        let point = (mouse.column, mouse.row);
        if mouse.kind == MouseEventKind::Moved {
            self.layout.pointer = Some(point);
        }
        if mouse.kind == MouseEventKind::Down(MouseButton::Left)
            && self.layout.close.get().contains(point.into())
        {
            if dialog.edit.is_some() {
                self.handle_settings_key(KeyEvent::from(KeyCode::Esc));
            } else {
                self.settings = None;
            }
            return true;
        }
        if dialog.edit.is_some() {
            let code = match mouse.kind {
                MouseEventKind::ScrollUp => KeyCode::Up,
                MouseEventKind::ScrollDown => KeyCode::Down,
                _ => return true,
            };
            self.handle_settings_key(KeyEvent::from(code));
            return true;
        }
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some((_, index)) = dialog
                    .hits
                    .iter()
                    .find(|(rect, _)| rect.contains(point.into()))
                {
                    dialog.selected = *index;
                }
            }
            MouseEventKind::ScrollUp => dialog.selected = dialog.selected.saturating_sub(1),
            MouseEventKind::ScrollDown => {
                dialog.selected =
                    (dialog.selected + 1).min(dialog.matching(self.locale).len().saturating_sub(1));
            }
            _ => {}
        }
        true
    }
}

fn setting_row(name: &str, value: &str, width: usize, selected: bool) -> Line<'static> {
    let value = truncate_display_width(value, width / 2);
    let value_width = UnicodeWidthStr::width(value.as_str());
    let marker = if selected { "› " } else { "  " };
    let left_width = width.saturating_sub(value_width).saturating_sub(1);
    let left = fit_display_width(&format!("{marker}{name}"), left_width);
    let row = format!("{left} {value}");
    let style = if selected {
        theme::style(theme::Role::Selected)
    } else {
        Style::default()
    };
    Line::styled(fit_display_width(&row, width), style)
}
