use super::*;

impl App {
    pub(super) fn prepare_transcript_layout(&mut self) {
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
            self.draw_ticks(frame, start, active, &anchors);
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
        start: usize,
        active: usize,
        anchors: &[(usize, String)],
    ) {
        use super::subcell_scrollbar::{SUBCELL, thumb_subs};

        let Some(track) = self.layout.scroll_track else {
            return;
        };
        let rail = track.area;
        let Some((thumb_start, thumb_end)) = thumb_subs(
            track.total as u32,
            track.visible as u32,
            start as u32,
            u32::from(rail.height),
        ) else {
            return;
        };
        let thumb_rows = thumb_start / SUBCELL..thumb_end.div_ceil(SUBCELL);
        let max_start = track.total - track.visible;
        let mut last_row = None;
        for (i, (anchor, _)) in anchors.iter().enumerate() {
            let row = (*anchor).min(max_start) * usize::from(rail.height - 1) / max_start;
            if last_row == Some(row) || thumb_rows.contains(&(row as u32)) {
                continue;
            }
            last_row = Some(row);
            let hit = Rect::new(rail.x, rail.y + row as u16, rail.width, 1);
            let hover = self
                .layout
                .pointer
                .is_some_and(|point| hit.contains(point.into()));
            let palette = theme::current();
            let style = if hover || i == active {
                Style::default().fg(palette.accent_brand)
            } else {
                palette.dim()
            };
            frame.render_widget(Span::styled(glyphs::choose("·", "."), style), hit);
            self.layout.timeline.push((hit, *anchor));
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
            let marker = self
                .layout
                .timeline
                .iter()
                .find(|(r, _)| r.contains(point.into()));
            if marker.is_some() {
                self.layout.scrollbar_drag = true;
            }
            marker.map(|(_, row)| *row)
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
