use super::*;
use crate::tui::popup::{
    DialogSize, fit_display_width, paint_dialog, selected_window_start, truncate_display_width,
    wrap_dialog_line,
};

impl App {
    pub(in crate::tui) fn draw_dsh_jobs(&mut self, frame: &mut Frame, area: Rect) {
        if self.pending_ask_user.is_some() || self.pending_permission.is_some() {
            return;
        }
        let Some(panel) = self.dsh.as_ref().and_then(|dsh| dsh.jobs.as_ref()) else {
            return;
        };
        let locale = self.locale;
        let size = DialogSize::Detail;
        let width = size.inner_width(area);
        let mut head = Vec::new();
        if let Some(notice) = panel.notice {
            head.extend(wrap_dialog_line(Line::raw(locale.text(notice)), width));
        }
        if panel.kill_pending {
            head.push(Line::raw(locale.text("tui.workbench_loading")));
        }
        let (rows, active, from_bottom, key) = panel.contents(locale, width);
        let footer = wrap_dialog_line(
            Line::styled(locale.text(key), theme::style(theme::Role::Dim)),
            width,
        );
        let layout = size.layout(area, head.len(), rows.len(), footer.len());
        let body_height = usize::from(layout.body.height);
        if let Some(output) = &panel.output
            && from_bottom.is_some()
        {
            output
                .max_offset
                .set(rows.len().saturating_sub(body_height));
        }
        let start = match from_bottom {
            Some(offset) => rows
                .len()
                .saturating_sub(body_height)
                .saturating_sub(offset),
            None => selected_window_start(active, rows.len(), body_height),
        };
        paint_dialog(
            frame,
            layout.outer,
            locale.text("tui.dsh_jobs_title"),
            false,
        );
        self.layout.modal(layout.outer);
        frame.render_widget(Paragraph::new(head), layout.head);
        let rows = rows
            .into_iter()
            .skip(start)
            .take(body_height)
            .collect::<Vec<_>>();
        frame.render_widget(Paragraph::new(rows), layout.body);
        frame.render_widget(Paragraph::new(footer), layout.footer);
    }

    pub(in crate::tui) fn dsh_jobs_mouse(&mut self, mouse: MouseEvent) -> bool {
        if self.pending_ask_user.is_some()
            || self.pending_permission.is_some()
            || !self.dsh_jobs_open()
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
        self.dsh_jobs_key(code.into())
    }
}

type Content = (Vec<Line<'static>>, usize, Option<usize>, &'static str);

impl Panel {
    fn contents(&self, locale: LocaleContext, width: usize) -> Content {
        if let Some(id) = &self.confirm {
            let job = self.jobs.iter().find(|job| &job.id == id);
            let mut rows =
                wrap_dialog_line(Line::raw(locale.text("tui.dsh_job_confirm_stop")), width);
            if let Some(job) = job {
                rows.push(Line::raw(truncate_display_width(
                    &display(&job.label),
                    width,
                )));
            }
            return (rows, 0, None, "tui.dsh_job_confirm_keys");
        }
        if let Some(observation) = &self.output {
            return (
                observation.rows(locale, width),
                0,
                Some(observation.from_bottom),
                "tui.dsh_job_output_keys",
            );
        }
        let rows = if let Some(key) = phase_label(self.phase) {
            vec![Line::raw(locale.text(key))]
        } else if self.jobs.is_empty() {
            vec![Line::raw(locale.text("tui.dsh_jobs_empty"))]
        } else {
            self.jobs
                .iter()
                .enumerate()
                .map(|(index, job)| job_row(job, index == self.selected, locale, width))
                .collect()
        };
        (rows, self.selected, None, "tui.dsh_jobs_keys")
    }
}

impl Observation {
    fn rows(&self, locale: LocaleContext, width: usize) -> Vec<Line<'static>> {
        let label = format!(
            "{}  ·  {}",
            display(&self.job.label),
            locale.text(status_label(self.job.status))
        );
        let mut rows = vec![Line::raw(truncate_display_width(&label, width))];
        if self.output.truncated {
            rows.push(Line::raw(locale.text("tui.dsh_job_output_truncated")));
        }
        rows.extend(
            self.output
                .text
                .lines()
                .flat_map(|line| wrap_dialog_line(Line::raw(display(line)), width)),
        );
        if self.output.text.is_empty() && self.phase == Phase::Ready {
            rows.push(Line::raw(locale.text("tui.dsh_job_output_empty")));
        }
        if let Some(key) = phase_label(self.phase) {
            rows.push(Line::raw(locale.text(key)));
        }
        if let Some(detail) = &self.job.detail {
            rows.extend(wrap_dialog_line(Line::raw(display(detail)), width));
        }
        rows
    }
}

fn job_row(job: &api::Job, selected: bool, locale: LocaleContext, width: usize) -> Line<'static> {
    let title = format!(
        "{}{}",
        if selected { "› " } else { "  " },
        display(&job.label)
    );
    let status = locale.text(status_label(job.status));
    let detail = match &job.progress {
        Some(progress) => format!("{status} · {}", display(progress)),
        None => status.to_owned(),
    };
    let left = width * 3 / 5;
    let row = format!(
        "{} {}",
        fit_display_width(&truncate_display_width(&title, left), left),
        truncate_display_width(&detail, width.saturating_sub(left + 1))
    );
    Line::styled(
        row,
        if selected {
            theme::style(theme::Role::Selected)
        } else {
            Style::default()
        },
    )
}

fn display(text: &str) -> String {
    text.chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

fn phase_label(phase: Phase) -> Option<&'static str> {
    match phase {
        Phase::Loading => Some("tui.workbench_loading"),
        Phase::Ready => None,
        Phase::Failed => Some("tui.dsh_job_stream_failed"),
        Phase::Unavailable => Some("tui.dsh_jobs_unavailable"),
    }
}

fn status_label(status: api::Status) -> &'static str {
    match status {
        api::Status::Running => "tui.dsh_job_running",
        api::Status::Stopping => "tui.dsh_job_stopping",
        api::Status::Completed => "tui.dsh_job_completed",
        api::Status::Killed => "tui.dsh_job_killed",
        api::Status::Failed => "tui.dsh_job_failed",
        api::Status::Unknown => "tui.dsh_job_unknown",
    }
}
