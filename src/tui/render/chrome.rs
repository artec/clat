use super::*;

#[derive(Default)]
pub(in crate::tui) struct LayoutRects {
    pub body: Rect,
    pub stop: Rect,
    pub sticky: Rect,
    pub sticky_row: usize,
    pub timeline: Vec<(Rect, usize)>,
    pub close: std::cell::Cell<Rect>,
    pub tabs: Vec<(Rect, usize)>,
    pub pointer: Option<(u16, u16)>,
}
impl LayoutRects {
    pub(in crate::tui) fn modal(&self, rect: Rect) {
        self.close.set(if rect.width >= 8 && rect.height > 0 {
            Rect::new(rect.right() - 5, rect.y, 3, 1)
        } else {
            Rect::default()
        });
    }
    pub(in crate::tui) fn draw_close(&self, frame: &mut Frame) {
        let hit = self.close.get();
        if !hit.is_empty() {
            let p = theme::current();
            let hover = self
                .pointer
                .is_some_and(|(x, y)| hit.contains((x, y).into()));
            frame.render_widget(
                Span::styled(
                    glyphs::choose("[✗]", "[x]"),
                    Style::default()
                        .bg(if hover { p.bg_hover } else { p.bg_base })
                        .fg(if hover { p.text_primary } else { p.gray_bright }),
                ),
                hit,
            );
        }
    }
}
impl App {
    pub(in crate::tui) fn draw_turn_status(&mut self, frame: &mut Frame, area: Rect, tick: u64) {
        self.layout.stop = Rect::default();
        if area.is_empty() {
            return;
        }
        let text = format!("[{}]", self.locale.text("tui.turn_stop_btn"));
        let w = (text.width() as u16).min(area.width);
        let stop = Rect::new(area.right() - w, area.y, w, 1);
        self.layout.stop = stop;
        let p = theme::current();
        let hovering = self
            .layout
            .pointer
            .is_some_and(|(x, y)| stop.contains((x, y).into()));
        let line = phase_line_localized(
            tick,
            self.phases.phase.unwrap_or(Phase::Thinking),
            self.phase_elapsed(),
            self.run_elapsed(),
            self.conversation.pending_steering_count(),
            self.cancel_requested,
            self.locale,
        );
        let left = Rect::new(area.x, area.y, area.width - w, 1);
        frame.render_widget(line, left);
        if left.width >= 60
            && let Some(usage) = self.last_turn_usage.as_ref()
        {
            let tokens = format!(
                " {}{} ",
                glyphs::choose("⇣", "↓"),
                format_tokens(usage.output_tokens)
            );
            frame.render_widget(
                Line::from(tokens)
                    .right_aligned()
                    .style(theme::style(theme::Role::Dim)),
                left,
            );
        }
        frame.render_widget(
            Span::styled(
                text,
                Style::default().fg(if hovering {
                    p.accent_error
                } else {
                    p.gray_bright
                }),
            ),
            stop,
        );
    }
    pub(in crate::tui) fn draw_top_line(
        &self,
        frame: &mut Frame,
        area: Rect,
        mut left: Vec<Span<'static>>,
        path: String,
        header: &HeaderModel<'_>,
    ) {
        let p = theme::current();
        if let Some(brand) = left.first_mut() {
            brand.style = Style::default()
                .fg(p.accent_brand)
                .add_modifier(Modifier::BOLD)
        }
        let inner = area.inner(Margin::new(1, 0));
        let width = usize::from(inner.width);
        let right_budget = width.saturating_sub(left.iter().map(Span::width).sum::<usize>() + 4);
        let mut right =
            compose_header_rest_localized(header, right_budget.min(width * 2 / 3), self.locale);
        if let Some(ver) = &self.update_version {
            right.insert(
                0,
                Span::styled(
                    self.locale.render(
                        &UiMessage::new("tui.update_available").arg("version", ver.as_str()),
                    ),
                    theme::style(theme::Role::Success),
                ),
            );
        }
        let right_w = right
            .iter()
            .map(Span::width)
            .sum::<usize>()
            .min(right_budget);
        let left_w = width.saturating_sub(right_w);
        left.push(Span::styled(
            format!(" · {path}"),
            theme::style(theme::Role::Dim),
        ));
        frame.render_widget(
            Line::from(left),
            Rect::new(inner.x, inner.y, left_w as u16, 1.min(inner.height)),
        );
        frame.render_widget(
            Line::from(right).right_aligned(),
            Rect::new(
                inner.x + left_w as u16,
                inner.y,
                right_w as u16,
                1.min(inner.height),
            ),
        );
        if area.height > 1 {
            frame.render_widget(
                Span::styled(
                    "─".repeat(area.width as usize),
                    Style::default().fg(p.prompt_border),
                ),
                Rect::new(area.x, area.y + 1, area.width, 1),
            )
        }
    }
    pub(in crate::tui) fn composer_chrome(&self, mut block: Block<'static>) -> Block<'static> {
        let p = theme::current();
        let plan = self
            .application
            .as_ref()
            .is_some_and(|a| a.plan_mode_active())
            || self.native_plan_active();
        let color = if plan {
            p.accent_plan
        } else if self.current_permission_mode() == PermissionMode::FullAccess {
            p.accent_warning
        } else if self
            .application
            .as_ref()
            .and_then(|a| a.goal().ok().flatten())
            .is_some_and(|g| g.armed)
        {
            p.accent_success
        } else if self.discovery_modal_open() || self.workbench.is_some() {
            p.prompt_border
        } else {
            p.prompt_border_active
        };
        if let Some(title) = &self.session_title {
            let shown =
                truncate_display_width(title, self.input_area.width.saturating_sub(12) as usize);
            block = block.title_top(
                Line::from(format!(" {shown} "))
                    .right_aligned()
                    .style(theme::style(theme::Role::Dim)),
            );
        }
        let hint = if self.input.text().contains('\n') {
            self.locale.text("tui.composer_multiline")
        } else {
            "^P · /help"
        };
        if self.input_area.width >= 60 {
            block = block.title_bottom(
                Line::from(format!(" {hint} "))
                    .right_aligned()
                    .style(theme::style(theme::Role::Faint)),
            )
        }
        block
            .border_type(glyphs::border_type())
            .border_style(Style::default().fg(color))
    }
}

impl App {
    pub(in crate::tui) fn welcome_animating(&self) -> bool {
        self.conversation.is_empty()
            && self.layout.body.width >= 38
            && self.layout.body.height >= 14
            && !self.running
            && !self.trust_prompt
            && !self.discovery_modal_open()
            && self.workbench.is_none()
            && self.language_picker.is_none()
    }
}

pub(in crate::tui) fn context_color(fraction: f64) -> ratatui::style::Color {
    let p = theme::current();
    let stops = [
        (0.0, p.text_secondary),
        (0.5, p.accent_brand),
        (0.7, p.accent_brand),
        (0.8, p.accent_warning),
        (0.9, p.accent_warning),
        (0.95, p.accent_error),
    ];
    for pair in stops.windows(2) {
        let [(a, low), (b, high)] = [pair[0], pair[1]];
        if fraction <= b {
            return theme::blend(low, high, ((fraction - a) / (b - a)).clamp(0.0, 1.0));
        }
    }
    p.accent_error
}
impl App {
    pub(super) fn context_suffix(&self, segments: &[String], budget: usize) -> Line<'static> {
        let numbers = if self.dsh.is_some() {
            self.dsh_context()
        } else {
            let window = if self.native.is_some() {
                self.native_window()
            } else {
                self.config.max_context_tokens.map(u64::from)
            };
            window.map(|w| {
                (
                    self.last_turn_usage
                        .as_ref()
                        .map_or(0, |u| u.input_tokens.saturating_add(u.output_tokens)),
                    w,
                )
            })
        };
        let Some(((used, total), (context, other))) = numbers.zip(segments.split_last()) else {
            let text = fit_status_suffix(segments, budget);
            return if text.is_empty() {
                Line::default()
            } else {
                Line::from(text)
            };
        };
        if context.width() > budget {
            return Line::from(fit_status_suffix(other, budget));
        }
        let fraction = (used as f64 / total.max(1) as f64).clamp(0.0, 1.0);
        let mut spans = Vec::new();
        let prefix = fit_status_suffix(other, budget.saturating_sub(context.width() + 3));
        let mut remaining = budget.saturating_sub(context.width());
        if !prefix.is_empty() {
            remaining = remaining.saturating_sub(prefix.width() + 3);
            spans.push(Span::raw(prefix));
            spans.push(Span::styled(" · ", theme::style(theme::Role::Faint)));
        }
        let color = context_color(fraction);
        if remaining >= 9 {
            let n = (fraction * 8.0).round() as usize;
            spans.push(Span::styled("█".repeat(n), Style::default().fg(color)));
            spans.push(Span::styled(
                format!("{} ", "░".repeat(8 - n)),
                theme::style(theme::Role::Faint),
            ));
        }
        spans.push(Span::styled(context.clone(), Style::default().fg(color)));
        Line::from(spans)
    }
}
