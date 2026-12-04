use super::*;

impl App {
    pub(super) fn prepare_transcript_layout(&mut self, width: u16) {
        self.layout.timeline.clear();
        self.layout.sticky = Rect::default();
        if self.conversation.is_empty() {
            return;
        }
        let gutter = self.conversation_area.width.min(2);
        self.conversation_area.x += gutter;
        self.conversation_area.width -= gutter;
        self.conversation
            .set_compact(super::layout_v2::effective_compact(
                self.appearance.compact,
                super::layout_v2::frame_rows(),
            ));
        if self.appearance.timeline
            && width >= 72
            && self
                .conversation_area
                .height
                .saturating_sub(self.conversation_indicator_rows() as u16)
                >= 5
            && self.conversation.turn_anchors(self.card_visibility).len() > 1
        {
            self.conversation_area.width = self.conversation_area.width.saturating_sub(2);
        }
    }
    pub(super) fn draw_navigation(&mut self, frame: &mut Frame, body: Rect, start: usize) -> u16 {
        if !self.appearance.timeline && !self.appearance.sticky {
            return 0;
        }
        let anchors = self.conversation.turn_anchors(self.card_visibility);
        if anchors.is_empty() {
            return 0;
        }
        let active = anchors
            .partition_point(|(row, _)| *row <= start)
            .saturating_sub(1);
        if self.appearance.timeline
            && frame.area().width >= 72
            && body.height >= 5
            && anchors.len() > 1
        {
            self.draw_ticks(frame, body, active, &anchors);
        }
        let (row, prompt) = &anchors[active];
        if self.appearance.sticky
            && self.conversation_scroll_from_bottom > 0
            && body.height >= 10
            && start > *row + usize::from(!self.appearance.compact)
            && anchors
                .get(active + 1)
                .is_none_or(|(next, _)| *next > start + 2)
        {
            let strip = Rect::new(
                body.x.saturating_sub(2),
                body.y,
                body.width.saturating_add(1),
                2,
            );
            self.layout.sticky = strip;
            self.layout.sticky_row = *row;
            let p = theme::current();
            let width = usize::from(strip.width);
            let text = format!(" {}{}", glyphs::prompt_arrow(), prompt);
            let text = popup::fit_display_width(&text, width.saturating_sub(2));
            let line = Line::from(vec![
                Span::styled(glyphs::accent_bar(), Style::default().fg(p.accent_user)),
                Span::raw(text),
                Span::raw("↑"),
            ])
            .style(theme::style(theme::Role::UserBlock));
            frame.render_widget(line, Rect { height: 1, ..strip });
            frame.render_widget(
                Span::styled("─".repeat(width), p.dim()),
                Rect::new(strip.x, strip.y + 1, strip.width, 1),
            );
            2
        } else {
            0
        }
    }
    fn draw_ticks(
        &mut self,
        frame: &mut Frame,
        body: Rect,
        active: usize,
        anchors: &[(usize, String)],
    ) {
        let rail = Rect::new(self.conversation_area.right(), body.y, 2, body.height);
        let room = usize::from(rail.height - 2);
        let first = active
            .saturating_sub(room / 2)
            .min(anchors.len().saturating_sub(room));
        let mut marks = vec![(0, active.saturating_sub(1), glyphs::choose("▴", "▲"))];
        for (i, _) in anchors.iter().enumerate().skip(first).take(room) {
            marks.push((
                1 + (i - first) as u16,
                i,
                if i == active {
                    glyphs::choose("━━", "══")
                } else {
                    " ─"
                },
            ));
        }
        marks.push((
            rail.height - 1,
            (active + 1).min(anchors.len() - 1),
            glyphs::choose("▾", "▼"),
        ));
        for (dy, i, mark) in marks {
            let hit = Rect::new(rail.x, rail.y + dy, 2, 1);
            let hover = self
                .layout
                .pointer
                .is_some_and(|(x, y)| hit.contains((x, y).into()));
            let p = theme::current();
            frame.render_widget(
                Span::styled(
                    if hover && mark == " ─" {
                        "──"
                    } else {
                        mark
                    },
                    if dy == 0 || dy == rail.height - 1 {
                        if i != active {
                            p.dim()
                        } else {
                            Style::default().fg(p.gray_dim)
                        }
                    } else if i == active {
                        Style::default()
                            .fg(p.accent_brand)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(if hover { p.text_primary } else { p.gray_dim })
                    },
                ),
                hit,
            );
            self.layout.timeline.push((hit, anchors[i].0));
        }
    }
    pub(super) fn chrome_mouse(&mut self, mouse: MouseEvent) -> bool {
        let point = (mouse.column, mouse.row);
        if mouse.kind == MouseEventKind::Moved {
            self.layout.pointer = Some(point);
        }
        let centered_modal = (self.discovery_modal_open() && !self.inline_dock_active())
            || self.language_picker.is_some();
        if mouse.kind != MouseEventKind::Down(MouseButton::Left) {
            return centered_modal;
        }
        if self.layout.close.get().contains(point.into()) {
            self.handle_terminal_escape();
            return true;
        }
        if self.viewer_active() {
            return false;
        }
        if centered_modal {
            return true;
        }
        if self.discovery.picker.is_some() || self.p1.file_picker.open {
            return false;
        }
        if self.workbench.is_some() {
            if let Some((_, i)) = self
                .layout
                .tabs
                .iter()
                .find(|(r, _)| r.contains(point.into()))
            {
                self.select_workbench_tab(*i);
            }
            return true;
        }
        if self.layout.stop.contains(point.into()) && self.running {
            self.cancel_active_turn();
            return true;
        }
        let target = if self.layout.sticky.contains(point.into()) {
            Some(self.layout.sticky_row)
        } else {
            self.layout
                .timeline
                .iter()
                .find(|(r, _)| r.contains(point.into()))
                .map(|(_, row)| *row)
        };
        if let Some(row) = target {
            self.conversation_scroll_from_bottom = self
                .conversation_rows
                .saturating_sub(self.conversation_visible_rows())
                .saturating_sub(row);
            self.selection = None;
            return true;
        }
        false
    }
}
