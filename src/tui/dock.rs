use super::*;
use ratatui::buffer::Buffer;

pub(super) const DOCK_MIN_COLS: u16 = 120;
const MAIN_MIN_COLS: u16 = 72;
const DOCK_MIN_WIDTH: u16 = 36;
const DOCK_DEFAULT_PCT: u16 = 38;
const DOCK_MAX_PCT: u16 = 55;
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
    width_pct: u16,
    dragging: bool,
    last_divider_click: Option<Instant>,
    frame: Rect,
    geometry: Option<SplitGeometry>,
    pub(super) close: Rect,
}

impl Default for DockState {
    fn default() -> Self {
        Self {
            focus: PaneFocus::Main,
            hidden: false,
            width_pct: DOCK_DEFAULT_PCT,
            dragging: false,
            last_divider_click: None,
            frame: Rect::default(),
            geometry: None,
            close: Rect::default(),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct SplitGeometry {
    pub(super) main: Rect,
    pub(super) divider: Rect,
    pub(super) dock: Rect,
}

fn percentage(width: u16, pct: u16) -> u16 {
    (u32::from(width) * u32::from(pct) / 100) as u16
}

pub(super) fn split_screen(area: Rect, width_pct: u16) -> Option<SplitGeometry> {
    if area.width < DOCK_MIN_COLS || area.width < MAIN_MIN_COLS + 1 + DOCK_MIN_WIDTH {
        return None;
    }
    let max = percentage(area.width, DOCK_MAX_PCT).min(area.width - MAIN_MIN_COLS - 1);
    let width = percentage(area.width, width_pct.min(DOCK_MAX_PCT)).clamp(DOCK_MIN_WIDTH, max);
    let main = Rect {
        width: area.width - width - 1,
        ..area
    };
    let divider = Rect::new(main.right(), area.y, 1, area.height);
    let dock = Rect::new(divider.right(), area.y, width, area.height);
    Some(SplitGeometry {
        main,
        divider,
        dock,
    })
}

pub(super) fn pct_from_pointer(area: Rect, pointer_x: u16) -> u16 {
    let pane_width = area.right().saturating_sub(pointer_x).min(area.width);
    let pct = u32::from(pane_width) * 100 / u32::from(area.width.max(1));
    let min = (u32::from(DOCK_MIN_WIDTH) * 100).div_ceil(u32::from(area.width.max(1)));
    (pct as u16).clamp((min as u16).min(DOCK_MAX_PCT), DOCK_MAX_PCT)
}

pub(super) fn paint_divider(
    buffer: &mut Buffer,
    divider: Rect,
    focused: bool,
    hovered: bool,
    dragging: bool,
) {
    let p = theme::current();
    let fg = if focused || hovered || dragging {
        p.accent_brand
    } else {
        p.prompt_border
    };
    for y in divider.y..divider.bottom() {
        buffer[(divider.x, y)]
            .set_symbol(glyphs::choose("│", "|"))
            .set_fg(fg);
    }
}

impl DockState {
    pub(in crate::tui) fn hover_targets(&self) -> [Rect; 2] {
        [
            self.close,
            self.geometry.map_or(Rect::default(), |split| split.divider),
        ]
    }

    fn press_divider(&mut self, now: Instant) {
        if self
            .last_divider_click
            .take()
            .is_some_and(|at| now.duration_since(at) < DOUBLE_CLICK)
        {
            self.width_pct = DOCK_DEFAULT_PCT;
            self.dragging = false;
        } else {
            self.last_divider_click = Some(now);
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
            split_screen(area, self.layout.dock.width_pct)
        } else {
            if self.workbench_is_modal() && self.layout.dock.focus != PaneFocus::Dock {
                self.focus_workbench();
            }
            self.reset_dock_gesture();
            None
        };
        self.layout.dock.geometry = split;
        split.map_or(area, |split| split.main)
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
        self.layout.dock.last_divider_click = None;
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
        if self.divider_mouse(mouse, split.divider) {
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
            self.layout.dock.last_divider_click = None;
            if split.main.contains(point) {
                self.layout.dock.focus = PaneFocus::Main;
            }
        }
        false
    }

    fn divider_mouse(&mut self, mouse: MouseEvent, divider: Rect) -> bool {
        let point = (mouse.column, mouse.row).into();
        if mouse.kind == MouseEventKind::Down(MouseButton::Left) && divider.contains(point) {
            self.selection = None;
            self.layout.dock.press_divider(Instant::now());
            return true;
        }
        if self.layout.dock.dragging {
            match mouse.kind {
                MouseEventKind::Drag(MouseButton::Left) => {
                    self.layout.dock.last_divider_click = None;
                    self.layout.dock.width_pct =
                        pct_from_pointer(self.layout.dock.frame, mouse.column);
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
                self.layout.dock.last_divider_click = None;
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
        let hovered = self
            .layout
            .pointer
            .is_some_and(|p| split.divider.contains(p.into()));
        paint_divider(
            frame.buffer_mut(),
            split.divider,
            self.layout.dock.focus == PaneFocus::Dock,
            hovered,
            self.layout.dock.dragging,
        );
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
        let mut block = modal_block(&title, warning);
        block = block.style(
            Style::default()
                .bg(theme::current().bg_dark)
                .fg(theme::current().text_primary),
        );
        if !warning && self.layout.dock.focus == PaneFocus::Dock {
            block = block.border_style(Style::default().fg(theme::current().accent_brand));
        }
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
        assert!(split_screen(Rect::new(0, 0, 119, 18), 38).is_none());
        for cols in [120, 121, 160, 240, 1024] {
            let area = Rect::new(3, 7, cols, 22);
            for pct in [0, 38, 55, 100] {
                let split = split_screen(area, pct).unwrap();
                assert_eq!(split.main.x, area.x);
                assert_eq!(split.divider.x, split.main.right());
                assert_eq!(split.divider.width, 1);
                assert_eq!(split.dock.x, split.divider.right());
                assert_eq!(split.dock.right(), area.right());
                assert_eq!(split.dock.height, area.height);
                assert!(split.main.width >= 72);
                assert!((36..=cols * 55 / 100).contains(&split.dock.width));
            }
        }
    }

    #[test]
    fn divider_drag_clamps_pct_and_double_click_resets_default() {
        let area = Rect::new(0, 0, 180, 26);
        assert_eq!(pct_from_pointer(area, 0), 55);
        assert_eq!(pct_from_pointer(area, 200), 20);
        let now = Instant::now();
        let mut dock = DockState {
            width_pct: 49,
            ..Default::default()
        };
        dock.press_divider(now);
        assert!(dock.dragging);
        dock.press_divider(now + Duration::from_millis(299));
        assert!(!dock.dragging);
        assert_eq!(dock.width_pct, 38);
        dock.width_pct = 54;
        dock.press_divider(now + Duration::from_secs(1));
        dock.press_divider(now + Duration::from_millis(1300));
        assert!(dock.dragging);
        assert_eq!(dock.width_pct, 54);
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
            harness.event(UiEvent::Terminal(Event::Mouse(MouseEvent {
                kind,
                column: area.x + 2,
                row: area.y + 2,
                modifiers: KeyModifiers::NONE,
            })));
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
                harness.app.layout.dock.width_pct = 44;
                ctrl(&mut harness, '\\');
                for ch in "/new".chars() {
                    harness.key(KeyCode::Char(ch));
                }
                harness.key(KeyCode::Enter);
                assert!(harness.app.workbench.is_none());
                assert_eq!(harness.app.layout.dock.width_pct, 44);
                assert!(harness.app.appearance.side_pane);
                assert_eq!(harness.app.layout.dock.focus, PaneFocus::Main);
            }
        }
    }
}
