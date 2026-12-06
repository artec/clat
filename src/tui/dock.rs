use super::*;

pub(super) const DOCK_MIN_COLS: u16 = 120;
const MAIN_MIN_COLS: u16 = 72;
const DOCK_MIN_WIDTH: u16 = 36;
const DOCK_GAP: u16 = 1;
const DOCK_DEFAULT_WIDTH: u16 = 46;
const DOUBLE_CLICK: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(in crate::tui) enum PaneFocus {
    #[default]
    Main,
    Dock,
}

pub(super) struct DockState {
    pub(super) focus: PaneFocus,
    hidden: bool,
    width_cols: u16,
    dragging: bool,
    last_resize_click: Option<Instant>,
    frame: Rect,
    geometry: Option<SplitGeometry>,
    pub(super) close: Rect,
}

impl Default for DockState {
    fn default() -> Self {
        Self {
            focus: PaneFocus::Main,
            hidden: false,
            width_cols: DOCK_DEFAULT_WIDTH,
            dragging: false,
            last_resize_click: None,
            frame: Rect::default(),
            geometry: None,
            close: Rect::default(),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct SplitGeometry {
    pub(super) main: Rect,
    pub(super) dock: Rect,
}

pub(super) fn split_screen(area: Rect, width_cols: u16) -> Option<SplitGeometry> {
    if area.width < DOCK_MIN_COLS || area.width < MAIN_MIN_COLS + DOCK_GAP + DOCK_MIN_WIDTH {
        return None;
    }
    let max = area.width - MAIN_MIN_COLS - DOCK_GAP;
    let width = width_cols.clamp(DOCK_MIN_WIDTH, max);
    let main = Rect {
        width: area.width - width - DOCK_GAP,
        ..area
    };
    let dock = Rect::new(main.right() + DOCK_GAP, area.y, width, area.height);
    Some(SplitGeometry { main, dock })
}

fn width_from_pointer(area: Rect, pointer_x: u16) -> u16 {
    let min_x = area.x + MAIN_MIN_COLS + DOCK_GAP;
    let max_x = area.right() - DOCK_MIN_WIDTH;
    area.right() - pointer_x.clamp(min_x, max_x)
}

impl DockState {
    pub(super) fn main_area(&self) -> Rect {
        self.geometry.map_or(self.frame, |split| split.main)
    }

    fn press_resize_handle(&mut self, now: Instant) {
        if self
            .last_resize_click
            .take()
            .is_some_and(|at| now.duration_since(at) < DOUBLE_CLICK)
        {
            self.width_cols = DOCK_DEFAULT_WIDTH;
            self.dragging = false;
        } else {
            self.last_resize_click = Some(now);
            self.dragging = true;
        }
    }
}

impl App {
    pub(super) fn workbench_docked(&self) -> bool {
        self.workbench.is_some() && !self.layout.dock.hidden && self.dock_allowed_for_width()
    }

    pub(super) fn workbench_is_modal(&self) -> bool {
        self.workbench.is_some() && !self.layout.dock.hidden && !self.workbench_docked()
    }

    pub(super) fn workbench_has_key_focus(&self) -> bool {
        self.workbench_is_modal()
            || (self.workbench_docked() && self.layout.dock.focus == PaneFocus::Dock)
    }

    pub(super) fn dock_allowed_for_width(&self) -> bool {
        self.appearance.side_pane && self.layout.dock.frame.width >= DOCK_MIN_COLS
    }

    pub(super) fn dock_frame(&mut self, area: Rect) -> Rect {
        self.layout.dock.frame = area;
        self.layout.dock.close = Rect::default();
        let split = if self.workbench_docked() {
            split_screen(area, self.layout.dock.width_cols)
        } else {
            if self.workbench_is_modal() && self.layout.dock.focus != PaneFocus::Dock {
                self.focus_workbench();
            }
            self.reset_dock_gesture();
            None
        };
        self.layout.dock.geometry = split;
        self.layout.dock.main_area()
    }

    pub(super) fn focus_workbench(&mut self) {
        self.layout.dock.hidden = false;
        self.layout.dock.focus = PaneFocus::Dock;
        self.selection = None;
        self.clear_main_popup_focus();
    }

    fn clear_main_popup_focus(&mut self) {
        self.discovery.find = None;
        self.discovery.picker = None;
        self.p1.file_picker.close();
    }

    pub(super) fn reset_dock_gesture(&mut self) {
        self.layout.dock.dragging = false;
        self.layout.dock.last_resize_click = None;
    }

    pub(super) fn open_or_focus_workbench(&mut self) {
        if self.workbench.is_some() {
            self.focus_workbench();
        } else {
            self.select_workbench_tab(0);
        }
    }

    pub(super) fn dismiss_workbench(&mut self) {
        if self.workbench_docked() {
            self.layout.dock.hidden = true;
        } else {
            self.workbench = None;
        }
        self.layout.dock.focus = PaneFocus::Main;
        self.reset_dock_gesture();
    }

    pub(super) fn clear_workbench_on_session_boundary(&mut self) {
        self.workbench = None;
        self.layout.dock.hidden = false;
        self.layout.dock.focus = PaneFocus::Main;
        self.reset_dock_gesture();
    }

    pub(super) fn toggle_dock(&mut self) {
        if self.workbench_docked() {
            self.dismiss_workbench();
        } else if self.dock_allowed_for_width() {
            if self.workbench.is_none() {
                self.select_workbench_tab(0);
            } else {
                self.focus_workbench();
            }
        }
    }

    pub(super) fn toggle_dock_focus(&mut self) {
        if self.workbench_docked() {
            self.layout.dock.focus = match self.layout.dock.focus {
                PaneFocus::Main => PaneFocus::Dock,
                PaneFocus::Dock => PaneFocus::Main,
            };
            self.selection = None;
            if self.layout.dock.focus == PaneFocus::Dock {
                self.clear_main_popup_focus();
            }
        }
    }

    pub(super) fn handle_dock_key(&mut self, key: KeyEvent) -> bool {
        if !self.dock_allowed_for_width() {
            return false;
        }
        if self.bindings.matches(keymap::Action::DockToggle, key) {
            self.toggle_dock();
        } else if self.workbench_docked() && self.bindings.matches(keymap::Action::DockFocus, key) {
            self.toggle_dock_focus();
        } else {
            return false;
        }
        true
    }

    pub(super) fn dock_mouse(&mut self, mouse: MouseEvent) -> bool {
        let Some(split) = self
            .layout
            .dock
            .geometry
            .filter(|_| self.workbench_docked())
        else {
            return false;
        };
        let point = (mouse.column, mouse.row).into();
        let resize_handle = Rect {
            width: 1,
            ..split.dock
        };
        if self.dock_resize_mouse(mouse, resize_handle) {
            return true;
        }
        if matches!(
            mouse.kind,
            MouseEventKind::Drag(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left)
        ) && (self.layout.scrollbar_drag
            || self
                .selection
                .as_ref()
                .is_some_and(|selection| selection.active))
        {
            return false;
        }
        if split.dock.contains(point) {
            return self.dock_pane_mouse(mouse);
        }
        if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
            self.layout.dock.last_resize_click = None;
            if split.main.contains(point) {
                self.layout.dock.focus = PaneFocus::Main;
            }
        }
        false
    }

    fn dock_resize_mouse(&mut self, mouse: MouseEvent, handle: Rect) -> bool {
        let point = (mouse.column, mouse.row).into();
        if mouse.kind == MouseEventKind::Down(MouseButton::Left) && handle.contains(point) {
            self.selection = None;
            self.layout.dock.press_resize_handle(Instant::now());
            return true;
        }
        if self.layout.dock.dragging {
            match mouse.kind {
                MouseEventKind::Drag(MouseButton::Left) => {
                    self.layout.dock.last_resize_click = None;
                    self.layout.dock.width_cols =
                        width_from_pointer(self.layout.dock.frame, mouse.column);
                    return true;
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    self.layout.dock.dragging = false;
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    fn dock_pane_mouse(&mut self, mouse: MouseEvent) -> bool {
        let point = (mouse.column, mouse.row).into();
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                self.focus_workbench();
                self.layout.dock.last_resize_click = None;
                self.selection = None;
                if self.layout.dock.close.contains(point) {
                    self.dismiss_workbench();
                } else {
                    self.click_workbench(point);
                }
            }
            MouseEventKind::ScrollUp => {
                self.scroll_workbench(-(self.appearance.wheel_rows as isize))
            }
            MouseEventKind::ScrollDown => {
                self.scroll_workbench(self.appearance.wheel_rows as isize)
            }
            _ => {}
        }
        true
    }

    pub(super) fn paint_workbench_dock(&mut self, frame: &mut Frame) {
        let Some(split) = self.layout.dock.geometry else {
            return;
        };
        self.draw_workbench_in(frame, split.dock, true);
    }

    pub(super) fn paint_dock_panel(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        title: &str,
        warning: bool,
    ) {
        let title = truncate_display_width(title, usize::from(area.width.saturating_sub(8)));
        let block = modal_block(&title, warning).style(
            Style::default()
                .bg(theme::current().bg_dark)
                .fg(theme::current().text_primary),
        );
        frame.render_widget(block, area);
        self.layout.dock.close = if area.width >= 8 && area.height > 0 {
            Rect::new(area.right().saturating_sub(5), area.y, 3, 1)
        } else {
            Rect::default()
        };
        self.layout.draw_close_at(frame, self.layout.dock.close);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_screen_enforces_min_width_and_fallback_below_120_cols() {
        assert!(split_screen(Rect::new(0, 0, 119, 18), DOCK_DEFAULT_WIDTH).is_none());
        for cols in [120, 121, 160, 240, 1024] {
            let area = Rect::new(3, 7, cols, 22);
            assert_eq!(
                split_screen(area, DOCK_DEFAULT_WIDTH).unwrap().dock.width,
                DOCK_DEFAULT_WIDTH
            );
            for width in [0, DOCK_DEFAULT_WIDTH, 60, cols] {
                let split = split_screen(area, width).unwrap();
                assert_eq!(split.main.x, area.x);
                assert_eq!(split.dock.x, split.main.right() + DOCK_GAP);
                assert_eq!(split.dock.right(), area.right());
                assert_eq!(split.dock.height, area.height);
                assert!(split.main.width >= 72);
                assert_eq!(
                    split.dock.width,
                    width.clamp(DOCK_MIN_WIDTH, cols - MAIN_MIN_COLS - DOCK_GAP)
                );
            }
        }
    }

    #[test]
    fn resize_clamps_columns_and_double_click_resets_default() {
        let area = Rect::new(0, 0, 180, 26);
        assert_eq!(width_from_pointer(area, 0), 107);
        assert_eq!(width_from_pointer(area, 200), 36);
        let now = Instant::now();
        let mut dock = DockState {
            width_cols: 49,
            ..Default::default()
        };
        dock.press_resize_handle(now);
        assert!(dock.dragging);
        dock.press_resize_handle(now + Duration::from_millis(299));
        assert!(!dock.dragging);
        assert_eq!(dock.width_cols, DOCK_DEFAULT_WIDTH);
        dock.width_cols = 54;
        dock.press_resize_handle(now + Duration::from_secs(1));
        dock.press_resize_handle(now + Duration::from_millis(1300));
        assert!(dock.dragging);
        assert_eq!(dock.width_cols, 54);
    }

    #[cfg(feature = "runtime-tests")]
    mod routing {
        use super::*;
        use crate::tui::snapshot_tests::Harness;

        fn workbench() -> Harness {
            let mut harness = Harness::trusted("dock-routing", 160, 28);
            for i in 1..34 {
                harness.app.conversation.push_user(format!("Task {i}"));
                harness.app.conversation.begin_live_round();
                harness.app.conversation.push_assistant_for_test("Result");
                harness.app.conversation.finish_live_round();
            }
            harness.draw_projection();
            harness.key(KeyCode::F(6));
            harness.draw_projection();
            harness
        }

        fn ctrl(harness: &mut Harness, key: char) {
            harness.key_with_modifiers(KeyCode::Char(key), KeyModifiers::CONTROL);
        }

        fn wheel(harness: &mut Harness, area: Rect, kind: MouseEventKind) {
            mouse(harness, area.x + 2, area.y + 2, kind);
        }

        fn mouse(harness: &mut Harness, column: u16, row: u16, kind: MouseEventKind) {
            harness.event(UiEvent::Terminal(Event::Mouse(MouseEvent {
                kind,
                column,
                row,
                modifiers: KeyModifiers::NONE,
            })));
        }

        #[test]
        fn dock_keeps_the_transcript_scrollbar_and_timeline_visible_and_usable() {
            let mut harness = workbench();
            let split = harness.app.layout.dock.geometry.unwrap();
            let track = harness.app.layout.scroll_track.unwrap();
            let thumb = subcell_scrollbar::thumb_rows(
                track.total,
                track.visible,
                harness.app.conversation_start,
                track.area.height,
            )
            .unwrap();
            let (tick, target) = harness
                .app
                .layout
                .timeline
                .iter()
                .copied()
                .find(|(_, row)| *row > 0 && *row < harness.app.conversation_start)
                .unwrap();
            assert!(split.main.contains((track.area.x, track.area.y).into()));
            assert!(track.area.contains((tick.x, tick.y).into()));
            let buffer = harness.terminal.backend().buffer();
            let thumb_y = track.area.y + thumb.start;
            assert_ne!(buffer[(track.area.x, thumb_y)].symbol(), " ");
            assert_ne!(buffer[(tick.x, tick.y)].symbol(), " ");

            mouse(
                &mut harness,
                track.area.x,
                thumb_y,
                MouseEventKind::Down(MouseButton::Left),
            );
            assert!(harness.app.layout.scrollbar_drag);
            assert!(!harness.app.layout.dock.dragging);
            for (y, offset) in [
                (track.area.y, track.total - track.visible),
                (track.area.bottom() - 1, 0),
            ] {
                mouse(
                    &mut harness,
                    split.dock.x,
                    y,
                    MouseEventKind::Drag(MouseButton::Left),
                );
                assert_eq!(harness.app.conversation_scroll_from_bottom, offset);
            }
            mouse(
                &mut harness,
                split.dock.x,
                track.area.bottom() - 1,
                MouseEventKind::Up(MouseButton::Left),
            );
            assert!(!harness.app.layout.scrollbar_drag);
            harness.draw_projection();
            mouse(
                &mut harness,
                tick.x,
                tick.y,
                MouseEventKind::Down(MouseButton::Left),
            );
            assert!(!harness.app.layout.dock.dragging);
            harness.draw_projection();
            assert_eq!(harness.app.conversation_start, target);
        }

        #[test]
        fn dragging_the_dock_left_border_resizes_the_pane() {
            let mut harness = workbench();
            let dock = harness.app.layout.dock.geometry.unwrap().dock;
            let y = dock.y + 5;
            mouse(
                &mut harness,
                dock.x,
                y,
                MouseEventKind::Down(MouseButton::Left),
            );
            assert!(!harness.app.layout.scrollbar_drag);
            mouse(
                &mut harness,
                dock.x - 8,
                y,
                MouseEventKind::Drag(MouseButton::Left),
            );
            harness.draw_projection();
            assert!(harness.app.layout.dock.geometry.unwrap().dock.width > dock.width);
            mouse(
                &mut harness,
                dock.x - 8,
                y,
                MouseEventKind::Up(MouseButton::Left),
            );
            assert!(!harness.app.layout.dock.dragging);
        }

        #[test]
        fn docked_focus_routing_keeps_main_input_usable_and_modal_predicates_accurate() {
            let mut harness = workbench();
            assert!(harness.app.workbench_docked());
            ctrl(&mut harness, '\\');
            assert_eq!(harness.app.layout.dock.focus, PaneFocus::Main);
            assert!(!harness.app.workbench_is_modal());
            harness.key(KeyCode::Char('q'));
            harness.event(UiEvent::Terminal(Event::Paste(" draft".into())));
            assert_eq!(harness.app.input.text(), "q draft");
            harness.key(KeyCode::Char(' '));
            harness.key(KeyCode::Char('@'));
            assert!(harness.app.p1.file_picker.open);
            ctrl(&mut harness, '\\');
            assert_eq!(harness.app.layout.dock.focus, PaneFocus::Dock);
            assert!(!harness.app.p1.file_picker.open);
            harness.key(KeyCode::Down);
            assert_eq!(harness.app.workbench.as_ref().unwrap().selected_row(), 1);
            harness.key(KeyCode::Esc);
            assert!(harness.app.workbench.is_some());
            assert!(!harness.app.workbench_docked());
            assert_eq!(harness.app.layout.dock.focus, PaneFocus::Main);
            ctrl(&mut harness, 'b');
            assert!(harness.app.workbench_docked());
            assert_eq!(harness.app.workbench.as_ref().unwrap().selected_row(), 1);
        }

        #[test]
        fn centered_settings_owns_keys_and_wheel_over_the_dock() {
            let mut harness = workbench();
            let geometry = harness.app.layout.dock.geometry.unwrap();
            ctrl(&mut harness, '\\');
            harness.app.open_settings();
            harness.draw_projection();
            ctrl(&mut harness, 'b');
            wheel(&mut harness, geometry.dock, MouseEventKind::ScrollDown);
            assert!(harness.app.settings.is_some());
            assert!(harness.app.workbench_docked());
            assert_eq!(harness.app.workbench.as_ref().unwrap().selected_row(), 0);
            harness.key(KeyCode::Esc);
            assert_eq!(harness.app.layout.dock.focus, PaneFocus::Main);
            assert!(harness.app.workbench_docked());
        }

        #[test]
        fn hover_wheel_scrolls_hovered_pane_without_stealing_focus() {
            let mut harness = workbench();
            let geometry = harness.app.layout.dock.geometry.unwrap();
            ctrl(&mut harness, '\\');
            let start = harness.app.conversation_scroll_from_bottom;
            wheel(&mut harness, geometry.dock, MouseEventKind::ScrollDown);
            assert_eq!(harness.app.layout.dock.focus, PaneFocus::Main);
            let selected = harness.app.workbench.as_ref().unwrap().selected_row();
            assert!(selected > 0);
            assert_eq!(harness.app.conversation_scroll_from_bottom, start);
            ctrl(&mut harness, '\\');
            wheel(&mut harness, geometry.main, MouseEventKind::ScrollUp);
            assert_eq!(harness.app.layout.dock.focus, PaneFocus::Dock);
            assert!(harness.app.conversation_scroll_from_bottom > start);
            assert_eq!(
                harness.app.workbench.as_ref().unwrap().selected_row(),
                selected
            );
        }

        #[test]
        fn session_switch_clears_docked_workbench_state_but_keeps_width_preference() {
            for owner in [None, Some(SessionId::new("prior-session"))] {
                let mut harness = workbench();
                harness.app.session_id = owner;
                harness.app.layout.dock.width_cols = 44;
                ctrl(&mut harness, '\\');
                for ch in "/new".chars() {
                    harness.key(KeyCode::Char(ch));
                }
                harness.key(KeyCode::Enter);
                assert!(harness.app.workbench.is_none());
                assert_eq!(harness.app.layout.dock.width_cols, 44);
                assert!(harness.app.appearance.side_pane);
                assert_eq!(harness.app.layout.dock.focus, PaneFocus::Main);
            }
        }
    }
}
