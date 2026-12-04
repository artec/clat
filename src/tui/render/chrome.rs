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
    pub hover_rows: std::cell::RefCell<Vec<Rect>>,
    pub pointer: Option<(u16, u16)>,
    pub branch_project: Option<PathBuf>,
    pub branch: Option<String>,
}
impl LayoutRects {
    pub(in crate::tui) fn hover_hit(&self, point: Option<(u16, u16)>) -> Option<Rect> {
        let p = point?.into();
        [self.close.get(), self.stop]
            .into_iter()
            .chain(self.timeline.iter().map(|v| v.0))
            .chain(self.hover_rows.borrow().iter().copied())
            .find(|r| r.contains(p))
    }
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
                    p.muted()
                        .bg(if hover { p.bg_hover } else { p.bg_base })
                        .add_modifier(if hover {
                            Modifier::BOLD
                        } else {
                            Modifier::empty()
                        })
                        .fg(if hover { p.text_primary } else { p.gray_bright }),
                ),
                hit,
            );
        }
    }
}
impl App {
    pub(super) fn request_header_branch(&mut self) {
        use clat_core::client_ports::git_read::GitReadQuery;
        let project = self.project.root();
        if self.trust_prompt
            || self.dsh.is_some()
            || self.dsh_connect.is_some()
            || self.layout.branch_project.as_deref() == Some(project)
        {
            return;
        }
        let Some(ui) = self.event_sender.clone() else {
            return;
        };
        let native = self.native_plugin_context();
        let local = self
            .application
            .as_ref()
            .and_then(|a| a.git_read_client().ok());
        if native.is_none() && local.is_none() {
            return;
        }
        let project = project.to_owned();
        self.layout.branch_project = Some(project.clone());
        self.layout.branch = None;
        std::thread::spawn(move || {
            let query = GitReadQuery::Repositories;
            let params = serde_json::json!({});
            let result = match (native, local) {
                (Some((client, _, _)), _) => client.call(query.rpc_method(), &params),
                (_, Some(client)) => client.query(query, params),
                _ => return,
            };
            let branch = result.ok().and_then(|value| {
                value["repositories"]
                    .as_array()?
                    .iter()
                    .find(|row| row["id"] == "project")?["branch"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            });
            let _ = ui.send(UiEvent::HeaderBranch(project, branch));
        });
    }

    pub(in crate::tui) fn draw_turn_status(&mut self, frame: &mut Frame, area: Rect, tick: u64) {
        self.layout.stop = Rect::default();
        if area.is_empty() {
            return;
        }
        let area = area.inner(Margin::new(1, 0));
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
        let line = if let Some(phase) = self.phases.phase {
            phase_line_localized(
                tick,
                phase,
                self.phase_elapsed(),
                self.run_elapsed(),
                self.conversation.pending_steering_count(),
                self.cancel_requested,
                self.locale,
            )
        } else {
            let key = if self.pending_permission.is_some() {
                "tui.approval_wait"
            } else if self.pending_ask_user.is_some() {
                "tui.question_wait"
            } else {
                "tui.running_enter_steers_esc_cancels"
            };
            Line::from(Span::styled(self.locale.text(key), p.muted()))
        };
        let mut left = Rect::new(area.x, area.y, area.width - w, 1);
        if left.width >= 60 && self.run_usage_acc.output_tokens > 0 {
            let tokens = format!(
                " {}{} ",
                glyphs::choose("⇣", "↓"),
                format_tokens(self.run_usage_acc.output_tokens)
            );
            let width = tokens.width() as u16;
            frame.render_widget(
                Span::styled(tokens, theme::style(theme::Role::Dim)),
                Rect::new(stop.x - width, stop.y, width, 1),
            );
            left.width -= width;
        }
        frame.render_widget(line, left);
        frame.render_widget(
            Span::styled(
                text,
                p.muted()
                    .add_modifier(if hovering {
                        Modifier::BOLD
                    } else {
                        Modifier::empty()
                    })
                    .fg(if hovering {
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
        let right = self.header_status(header, width, right_budget);
        let right_w = right
            .iter()
            .map(Span::width)
            .sum::<usize>()
            .min(right_budget);
        let left_w = width.saturating_sub(right_w);
        if let Some(branch) = self.layout.branch.as_ref().filter(|_| left_w >= 24) {
            left.push(Span::styled(
                format!(" {} {branch}", glyphs::choose("⎇", "*")),
                Style::default().fg(p.text_secondary),
            ));
        }
        let used = left.iter().map(Span::width).sum::<usize>() + 3;
        let short = std::path::Path::new(&path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&path);
        let path = if path.width() + used > left_w {
            short
        } else {
            &path
        };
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
    fn header_status(
        &self,
        header: &HeaderModel<'_>,
        width: usize,
        right_budget: usize,
    ) -> Vec<Span<'static>> {
        let mode = self.current_permission_mode();
        let permission = self.locale.text(match mode {
            PermissionMode::ReadOnly => "web.read_only",
            PermissionMode::ProjectWrite => "web.project_write",
            PermissionMode::FullAccess => "web.full_access",
        });
        let update = self.update_version.as_ref().map(|v| {
            self.locale
                .render(&UiMessage::new("tui.update_available").arg("version", v.as_str()))
        });
        let budget = right_budget.min(width * 2 / 3);
        let update = update.filter(|text| text.width() + 6 <= budget);
        let available = budget.saturating_sub(update.as_ref().map_or(0, |u| u.width() + 3));
        let show_mode = width >= 68 && available >= permission.width() + 6;
        let mut right = compose_header_rest_localized(
            header,
            available.saturating_sub(if show_mode { permission.width() + 3 } else { 0 }),
            self.locale,
        );
        if show_mode {
            let style = if mode == PermissionMode::FullAccess {
                theme::style(theme::Role::Warning).add_modifier(Modifier::BOLD)
            } else {
                theme::style(theme::Role::Dim)
            };
            right.push(Span::styled(format!(" · {permission}"), style));
        }
        if let Some(update) = update {
            if !right.is_empty() {
                right.insert(0, Span::styled(" · ", theme::current().dim()));
            }
            right.insert(0, Span::styled(update, theme::style(theme::Role::Success)));
        }
        right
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
            self.locale.text("tui.composer_command_hint")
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
            && self.discovery.picker.is_none()
            && !self.p1.file_picker.open
            && theme::level() != theme::ColorLevel::None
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
        let prefix = fit_status_suffix(other, budget);
        if context.width() + prefix.width() + 3 * usize::from(!prefix.is_empty()) > budget
            || prefix != other.join(" · ")
        {
            return Line::from(fit_status_suffix(other, budget));
        }
        let fraction = (used as f64 / total.max(1) as f64).clamp(0.0, 1.0);
        let mut spans = Vec::new();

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
