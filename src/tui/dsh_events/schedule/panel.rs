use super::*;
use crate::tui::popup::{
    DialogSize, fit_display_width, paint_dialog, selected_window_start, truncate_display_width,
    wrap_dialog_line,
};

impl App {
    pub(in crate::tui) fn draw_dsh_schedule(&mut self, frame: &mut Frame, area: Rect) {
        if self.pending_ask_user.is_some() || self.pending_permission.is_some() {
            return;
        }
        let Some(panel) = self.dsh.as_ref().and_then(|dsh| dsh.schedule.as_ref()) else {
            return;
        };
        let locale = self.locale;
        let size = DialogSize::Detail;
        let width = size.inner_width(area);
        let (rows, active, key) = panel.content(locale, width);
        let head = if panel.pending {
            Some("tui.workbench_loading")
        } else {
            panel.notice
        }
        .into_iter()
        .flat_map(|key| wrap_dialog_line(Line::raw(locale.text(key)), width))
        .collect::<Vec<_>>();
        let footer = wrap_dialog_line(
            Line::styled(locale.text(key), theme::style(theme::Role::Dim)),
            width,
        );
        let layout = size.layout(area, head.len(), rows.len(), footer.len());
        let height = usize::from(layout.body.height);
        let start = selected_window_start(active, rows.len(), height);
        let visible = rows
            .into_iter()
            .skip(start)
            .take(height)
            .collect::<Vec<_>>();
        paint_dialog(
            frame,
            layout.outer,
            locale.text("tui.dsh_schedule_title"),
            false,
        );
        self.layout.modal(layout.outer);
        frame.render_widget(Paragraph::new(head), layout.head);
        frame.render_widget(Paragraph::new(visible), layout.body);
        frame.render_widget(Paragraph::new(footer), layout.footer);
    }

    pub(in crate::tui) fn dsh_schedule_mouse(&mut self, mouse: MouseEvent) -> bool {
        if self.pending_ask_user.is_some()
            || self.pending_permission.is_some()
            || !self.dsh_schedule_open()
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
        self.dsh_schedule_key(code.into())
    }
}

impl Panel {
    fn content(
        &self,
        locale: LocaleContext,
        width: usize,
    ) -> (Vec<Line<'static>>, usize, &'static str) {
        if let Some(review) = &self.confirmation {
            let mut rows = wrap_dialog_line(Line::raw(locale.text(review.label)), width);
            for value in &review.preview {
                rows.extend(wrap_dialog_line(
                    Line::raw(form::clean_text(value).replace('\n', " ↵ ")),
                    width,
                ));
            }
            let active = self.detail_offset.min(rows.len().saturating_sub(1));
            return (rows, active, "tui.dsh_schedule_confirm_keys");
        }
        if let Some(form) = &self.form {
            let (rows, active) = form.rows(locale, width);
            return (rows, active, "tui.dsh_schedule_form_keys");
        }
        if let Some(history) = &self.history {
            let (rows, active) = history.rows(locale, width);
            return (rows, active, "tui.dsh_schedule_history_keys");
        }
        if self.detail
            && let Some(entry) = self.selected()
        {
            let rows: Vec<_> = [
                entry.title.clone(),
                format!(
                    "{} · {}",
                    locale.text(label(entry.status)),
                    entry.scheduled_at
                ),
                entry.timing_text().unwrap_or_default(),
                form::target_text(&entry.target),
                entry.prompt.clone(),
            ]
            .iter()
            .flat_map(|text| {
                wrap_dialog_line(
                    Line::raw(form::clean_text(text).replace('\n', " ↵ ")),
                    width,
                )
            })
            .collect();
            let active = self.detail_offset.min(rows.len().saturating_sub(1));
            return (rows, active, "tui.dsh_schedule_keys");
        }
        let rows = if self.loaded && self.rows.is_empty() {
            vec![Line::raw(locale.text("tui.dsh_schedule_empty"))]
        } else {
            self.rows
                .iter()
                .enumerate()
                .map(|(index, entry)| row(entry, index == self.selected, locale, width))
                .collect()
        };
        (rows, self.selected, "tui.dsh_schedule_keys")
    }
}

impl HistoryView {
    fn rows(&self, locale: LocaleContext, width: usize) -> (Vec<Line<'static>>, usize) {
        let mut rows = vec![Line::raw(locale.text("tui.dsh_schedule_deliveries"))];
        if self.truncated {
            rows.push(Line::raw(locale.text("tui.dsh_schedule_history_truncated")));
        }
        if self.records.is_empty() {
            rows.push(Line::raw(locale.text("tui.dsh_schedule_no_deliveries")));
        }
        let active = rows.len() + self.offset;
        rows.extend(self.records.iter().map(|row| {
            Line::raw(truncate_display_width(
                &format!("{}  {}", row.delivered_at, row.target_session_id),
                width,
            ))
        }));
        (rows, active)
    }
}

fn row(entry: &api::Entry, selected: bool, locale: LocaleContext, width: usize) -> Line<'static> {
    let title = format!(
        "{}{}",
        if selected { "› " } else { "  " },
        form::clean_text(&entry.title)
    );
    let meta = format!(
        "{} · {}",
        locale.text(label(entry.status)),
        entry.scheduled_at
    );
    let split = width / 2;
    let text = format!(
        "{} {}",
        fit_display_width(&truncate_display_width(&title, split), split),
        truncate_display_width(&meta, width.saturating_sub(split + 1))
    );
    Line::styled(
        text,
        if selected {
            theme::style(theme::Role::Selected)
        } else {
            Style::default()
        },
    )
}

fn label(status: api::Status) -> &'static str {
    match status {
        api::Status::Active => "tui.dsh_schedule_active",
        api::Status::Paused => "tui.dsh_schedule_paused",
        api::Status::Ended => "tui.dsh_schedule_ended",
        api::Status::Unknown => "tui.dsh_job_unknown",
    }
}
