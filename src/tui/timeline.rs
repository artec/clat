use super::*;

const STICKY_ROWS: u16 = 3;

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
            .partition_point(|anchor| anchor.row <= start)
            .saturating_sub(1);
        if self.appearance.timeline
            && frame.area().width >= 72
            && body.height >= 5
            && anchors.len() > 1
        {
            self.draw_ticks(frame, start, active, &anchors);
        }
        let anchor = &anchors[active];
        if self.appearance.sticky
            && body.height >= 10
            && start > anchor.row + usize::from(!self.appearance.compact)
            && anchors
                .get(active + 1)
                .is_none_or(|next| next.row > start + usize::from(STICKY_ROWS))
        {
            self.paint_sticky_question(frame, body, anchor.row, &anchor.prompt, &anchor.trail)
        } else {
            0
        }
    }
    fn paint_sticky_question(
        &mut self,
        frame: &mut Frame,
        body: Rect,
        row: usize,
        prompt: &str,
        trail: &str,
    ) -> u16 {
        let strip = sticky_strip(frame.area(), body);
        clear_cells(frame, strip);
        self.layout.sticky = strip;
        self.layout.sticky_row = row;
        let style = theme::style(theme::Role::UserBlock);
        let width = usize::from(strip.width);
        let bar = Span::styled(
            glyphs::accent_bar(),
            Style::default().fg(theme::current().accent_user),
        );
        let pad = Line::from(vec![
            bar.clone(),
            Span::styled(" ".repeat(width.saturating_sub(1)), style),
        ])
        .style(style);
        let question = sticky_question_line(width, &bar, prompt, trail);
        for (offset, line) in [pad.clone(), question, pad].into_iter().enumerate() {
            frame.render_widget(
                line,
                Rect::new(strip.x, strip.y + offset as u16, strip.width, 1),
            );
        }
        STICKY_ROWS
    }
}

fn sticky_question_line(
    width: usize,
    bar: &Span<'static>,
    prompt: &str,
    trail: &str,
) -> Line<'static> {
    let style = theme::style(theme::Role::UserBlock);
    let room = width.saturating_sub(1);
    let trail_width = unicode_width::UnicodeWidthStr::width(trail);
    let show = !trail.is_empty() && trail_width + 2 < room;
    let text_room = if show { room - trail_width - 1 } else { room };
    let text = popup::fit_display_width(
        &format!(" {}{}", glyphs::prompt_arrow(), prompt),
        text_room.max(1),
    );
    let gap = text_room.saturating_sub(unicode_width::UnicodeWidthStr::width(text.as_str()));
    let mut spans = vec![
        bar.clone(),
        Span::styled(format!("{text}{}", " ".repeat(gap)), style),
    ];
    if show {
        spans.push(Span::styled(
            format!("{trail} "),
            super::conversation::message_time_style(),
        ));
    }
    Line::from(spans).style(style)
}

fn sticky_strip(frame: Rect, body: Rect) -> Rect {
    let x = body.x.saturating_sub(2).max(frame.x);
    let right = body.right().min(frame.right());
    Rect {
        x,
        y: body.y,
        width: right.saturating_sub(x),
        height: STICKY_ROWS.min(body.height),
    }
}

/// Ratatui patches modifiers onto the cell already drawn underneath. A link's
/// underline otherwise stays visible on the pinned question.
fn clear_cells(frame: &mut Frame, area: Rect) {
    let buffer = frame.buffer_mut();
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            if let Some(cell) = buffer.cell_mut((x, y)) {
                cell.reset();
            }
        }
    }
}

impl App {
    fn draw_ticks(
        &mut self,
        frame: &mut Frame,
        start: usize,
        active: usize,
        anchors: &[super::conversation::TurnAnchor],
    ) {
        let Some(track) = self.layout.scroll_track else {
            return;
        };
        let rail = track.area;
        let Some(thumb_rows) =
            super::subcell_scrollbar::thumb_rows(track.total, track.visible, start, rail.height)
        else {
            return;
        };
        let max_start = track.total - track.visible;
        let rail_row = |anchor: &super::conversation::TurnAnchor| {
            (anchor.row.min(max_start) * usize::from(rail.height - 1) / max_start) as u16
        };
        let mut remaining = anchors;
        while let Some(anchor) = remaining.first() {
            let i = anchors.len() - remaining.len();
            let row = rail_row(anchor);
            let next = remaining.partition_point(|anchor| rail_row(anchor) <= row);
            remaining = &remaining[next..];
            if thumb_rows.contains(&row) {
                continue;
            }
            let hit = Rect::new(rail.x, rail.y + row, rail.width, 1);
            let hover = self
                .layout
                .pointer
                .is_some_and(|point| hit.contains(point.into()));
            let palette = theme::current();
            let style = if hover || i == active {
                Style::default().fg(palette.accent_brand)
            } else {
                Style::default().fg(palette.gray)
            };
            frame.render_widget(Span::styled(glyphs::choose("━", "-"), style), hit);
            self.layout.timeline.push((hit, anchor.row));
        }
    }
    pub(super) fn chrome_mouse(&mut self, mouse: MouseEvent) -> bool {
        let point = (mouse.column, mouse.row);
        if mouse.kind == MouseEventKind::Moved {
            self.layout.pointer = Some(point);
        }
        let centered_modal = self.discovery_centered_modal_open() || self.language_picker.is_some();
        if !centered_modal && !self.viewer_active() && self.dock_mouse(mouse) {
            return true;
        }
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
            use super::shortcuts_bar::Surface;
            let accepts_rows = matches!(
                self.modal_shortcut_surface(),
                Some(Surface::Session | Surface::ModelPicker | Surface::ModelEditor)
            );
            return !accepts_rows
                || self
                    .picker_rows_area
                    .is_none_or(|body| !body.contains(point.into()));
        }
        if self.discovery.picker.is_some() || self.p1.file_picker.open {
            return false;
        }
        if self.workbench_is_modal() {
            self.click_workbench(point.into());
            return true;
        }
        if self.layout.earlier.get().contains(point.into()) {
            self.jump_to_earlier();
            self.selection = None;
            return true;
        }
        if self.layout.later.get().contains(point.into()) {
            self.jump_to_latest();
            self.selection = None;
            return true;
        }
        if self.layout.stop.contains(point.into()) && self.running {
            self.cancel_active_turn();
            return true;
        }
        let clicked_sticky = self.layout.sticky.contains(point.into());
        let target = if clicked_sticky {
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
            self.place_conversation_start(row);
            self.selection = None;
            self.layout.pressed_content = None;
            if clicked_sticky {
                self.maybe_load_older_conversation();
            }
            return true;
        }
        false
    }
}
