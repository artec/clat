use std::io::IsTerminal;
use std::sync::atomic::{AtomicU8, Ordering};

use super::*;

pub(super) const DOCK_MIN_COLS: u16 = 120;
const MAIN_MIN_COLS: u16 = 72;
const DOCK_MIN_WIDTH: u16 = 42;
const DOCK_GAP: u16 = 1;
const DOCK_DEFAULT_WIDTH: u16 = 47;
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
    /// Gap column plus the workbench's left edge. Empty unless the pane is docked.
    pub(super) resize: Rect,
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
            resize: Rect::default(),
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

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct InspectorLayout {
    pub(super) tabs: Rect,
    pub(super) rule: Rect,
    pub(super) body: Rect,
    pub(super) footer: Rect,
}

impl App {
    pub(super) fn workbench_docked(&self) -> bool {
        self.workbench
            .as_ref()
            .is_some_and(workbench::Workbench::is_inspector_tab)
            && !self.layout.dock.hidden
            && self.dock_allowed_for_width()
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
        self.layout.dock.resize = split.map(resize_handle).unwrap_or_default();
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
        if self
            .workbench
            .as_ref()
            .is_some_and(workbench::Workbench::is_inspector_tab)
        {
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
            if self
                .workbench
                .as_ref()
                .is_some_and(workbench::Workbench::is_inspector_tab)
            {
                self.focus_workbench();
            } else {
                self.select_workbench_tab(0);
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
        if self.dock_resize_mouse(mouse, self.layout.dock.resize) {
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
                self.handle_wheel_scroll(super::scroll_smooth::ScrollTarget::Workbench, true);
            }
            MouseEventKind::ScrollDown => {
                self.handle_wheel_scroll(super::scroll_smooth::ScrollTarget::Workbench, false);
            }
            _ => {}
        }
        true
    }

    pub(super) fn paint_workbench_dock(
        &mut self,
        frame: &mut Frame,
        top_pad: u16,
        bottom_pad: u16,
    ) {
        let Some(split) = self.layout.dock.geometry else {
            return;
        };
        let hot = self.resize_line_hot();
        self.draw_docked_inspector(frame, split.dock, top_pad, bottom_pad, hot);
    }

    fn resize_line_hot(&self) -> bool {
        self.layout.dock.dragging
            || self
                .layout
                .pointer
                .is_some_and(|point| self.layout.dock.resize.contains(point.into()))
    }

    fn hover_pointer_kind(&self) -> PointerKind {
        if self.resize_line_hot() {
            return PointerKind::Resize;
        }
        let on_target = self.layout.pointer.is_some_and(|point| {
            let hit = point.into();
            self.layout.sticky.contains(hit)
                || self.layout.context_usage.get().contains(hit)
                || self
                    .layout
                    .copy_button
                    .is_some_and(|rect| rect.contains(hit))
                || self
                    .layout
                    .enlarge_button
                    .is_some_and(|rect| rect.contains(hit))
                || self.layout.link_popover.as_ref().is_some_and(|popover| {
                    popover.buttons.iter().any(|(rect, _)| rect.contains(hit))
                })
                || self
                    .layout
                    .table_actions
                    .iter()
                    .any(|(rect, _, _)| rect.contains(hit))
                || self.layout.links.iter().any(|(rect, _)| rect.contains(hit))
        });
        if on_target {
            PointerKind::Link
        } else {
            PointerKind::Default
        }
    }

    pub(super) fn sync_hover_pointer(&self) {
        sync_pointer(self.hover_pointer_kind());
    }

    #[cfg(test)]
    pub(super) fn hover_uses_link_pointer(&self) -> bool {
        matches!(self.hover_pointer_kind(), PointerKind::Link)
    }

    /// 无框一体化伴读边栏表面：铺静谧底色、仅绘左侧单细竖线（激活态亮品牌色，失焦态极淡），
    /// 返回与左主区基准线平齐的顶栏/指示线/正文/底栏矩形。
    pub(super) fn paint_inspector_surface(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        top_pad: u16,
        bottom_pad: u16,
        hot: bool,
    ) -> InspectorLayout {
        let p = theme::current();
        let focused = self.layout.dock.focus == PaneFocus::Dock;
        if !p.is_bandless() {
            frame.render_widget(
                Block::default().style(Style::default().bg(p.bg_dark).fg(p.text_primary)),
                area,
            );
        }
        // 仅在右栏左边缘画 1 列单竖线（gap 列保持干净留白），绝不出现双竖线套娃：
        // 失焦安静为暗灰细线，激活亮起品牌色细线，悬停/拖拽抓手时提粗为品牌色粗竖线。
        let edge_fg = if focused || hot {
            p.accent_brand
        } else {
            p.gray_dim
        };
        let edge_glyph = if hot {
            glyphs::accent_bar()
        } else {
            resize_line_glyph()
        };
        let edge = Line::from(Span::styled(edge_glyph, Style::default().fg(edge_fg)));
        frame.render_widget(
            Paragraph::new(vec![edge; usize::from(area.height)]),
            Rect::new(area.x, area.y, 1.min(area.width), area.height),
        );
        let layout = inspector_sections(area, top_pad, bottom_pad);
        self.paint_inspector_close(frame, layout.tabs, focused);
        layout
    }

    fn paint_inspector_close(&mut self, frame: &mut Frame, tabs: Rect, focused: bool) {
        let close = if tabs.width >= 6 && tabs.height > 0 {
            Rect::new(tabs.right().saturating_sub(3), tabs.y, 3, 1)
        } else {
            Rect::default()
        };
        self.layout.dock.close = close;
        if close.is_empty() {
            return;
        }
        let p = theme::current();
        let hover = self
            .layout
            .pointer
            .is_some_and(|(x, y)| close.contains((x, y).into()));
        let mut style = Style::default().fg(if hover {
            p.text_primary
        } else if focused {
            p.gray_bright
        } else {
            p.gray_dim
        });
        if hover {
            style = style.add_modifier(Modifier::BOLD);
            if !p.is_bandless() {
                style = style.bg(p.bg_hover);
            }
        }
        frame.render_widget(
            Span::styled(format!(" {} ", glyphs::choose("×", "x")), style),
            close,
        );
    }
}

/// 计算无框右栏内部各区域：左竖线 1 列 + 左右各 2 列呼吸边距，上下与左主区对齐。
fn inspector_sections(area: Rect, top_pad: u16, bottom_pad: u16) -> InspectorLayout {
    let left_inset = 3u16.min(area.width);
    let right_inset = 2u16.min(area.width.saturating_sub(left_inset));
    let x = area.x.saturating_add(left_inset);
    let width = area.width.saturating_sub(left_inset + right_inset);
    let top_y = area.y.saturating_add(top_pad).min(area.bottom());
    let usable_bottom = area.bottom().saturating_sub(bottom_pad).max(top_y);
    let usable_h = usable_bottom.saturating_sub(top_y);
    if width == 0 || usable_h == 0 {
        return InspectorLayout::default();
    }
    let tabs = Rect::new(x, top_y, width, 1);
    let rule_h = u16::from(usable_h >= 2);
    let rule = Rect::new(x, top_y + 1, width, rule_h);
    let footer_h = u16::from(usable_h >= 4);
    let footer = Rect::new(x, usable_bottom.saturating_sub(footer_h), width, footer_h);
    let body_top = top_y + 1 + rule_h + u16::from(usable_h >= 6);
    let body_bottom = footer.y;
    let body = Rect::new(
        x,
        body_top.min(body_bottom),
        width,
        body_bottom.saturating_sub(body_top),
    );
    InspectorLayout {
        tabs,
        rule,
        body,
        footer,
    }
}

/// The blank column between the panes, plus the workbench's left edge.
fn resize_handle(split: SplitGeometry) -> Rect {
    Rect {
        x: split.dock.x.saturating_sub(DOCK_GAP),
        y: split.dock.y,
        width: DOCK_GAP + 1,
        height: split.dock.height,
    }
}

fn resize_line_glyph() -> &'static str {
    glyphs::choose("│", "|")
}

fn resize_pointer_name(term_program: Option<&str>, iterm_session: bool) -> &'static str {
    if term_program == Some("iTerm.app") || iterm_session {
        "sb_h_double_arrow"
    } else {
        "ew-resize"
    }
}

/// Ghostty and Kitty take the CSS name. iTerm2 only accepts X11 names.
fn link_pointer_name(term_program: Option<&str>, iterm_session: bool) -> &'static str {
    if term_program == Some("iTerm.app") || iterm_session {
        "hand2"
    } else {
        "pointer"
    }
}

fn pointer_sequence(name: &str) -> String {
    format!("\u{1b}]22;{name}\u{1b}\\")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PointerKind {
    Default = 0,
    Resize = 1,
    Link = 2,
}

static POINTER: AtomicU8 = AtomicU8::new(0);

fn sync_pointer(kind: PointerKind) {
    if POINTER.swap(kind as u8, Ordering::AcqRel) == kind as u8 {
        return;
    }
    emit_pointer_shape(kind);
}

pub(super) fn reset_resize_pointer() {
    if POINTER.swap(PointerKind::Default as u8, Ordering::AcqRel) != PointerKind::Default as u8 {
        emit_pointer_shape(PointerKind::Default);
    }
}

fn emit_pointer_shape(kind: PointerKind) {
    if cfg!(test) || !std::io::stdout().is_terminal() {
        return;
    }
    let iterm = std::env::var_os("ITERM_SESSION_ID").is_some();
    let program = std::env::var("TERM_PROGRAM").ok();
    let name = match kind {
        PointerKind::Default => "default",
        PointerKind::Resize => resize_pointer_name(program.as_deref(), iterm),
        PointerKind::Link => link_pointer_name(program.as_deref(), iterm),
    };
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(pointer_sequence(name).as_bytes());
    let _ = out.flush();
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
        assert_eq!(width_from_pointer(area, 200), 42);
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

    #[test]
    fn resize_pointer_uses_the_horizontal_shape() {
        assert_eq!(resize_pointer_name(Some("ghostty"), false), "ew-resize");
        assert_eq!(resize_pointer_name(None, false), "ew-resize");
        assert_eq!(
            resize_pointer_name(Some("iTerm.app"), false),
            "sb_h_double_arrow"
        );
        assert_eq!(resize_pointer_name(None, true), "sb_h_double_arrow");
        assert_eq!(pointer_sequence("ew-resize"), "\u{1b}]22;ew-resize\u{1b}\\");
        assert_eq!(
            pointer_sequence("sb_h_double_arrow"),
            "\u{1b}]22;sb_h_double_arrow\u{1b}\\"
        );
        assert_eq!(pointer_sequence("default"), "\u{1b}]22;default\u{1b}\\");
        assert_eq!(link_pointer_name(Some("ghostty"), false), "pointer");
        assert_eq!(link_pointer_name(Some("iTerm.app"), false), "hand2");
        assert_eq!(link_pointer_name(None, true), "hand2");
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
            harness.app.prepare_workbench_rounds();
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
        fn single_borderless_divider_reflects_focus_hover_and_drag_without_double_lines() {
            let mut harness = workbench();
            let dock = harness.app.layout.dock.geometry.unwrap().dock;
            let handle = harness.app.layout.dock.resize;
            let y = dock.y + 4;
            assert_eq!(handle.x, dock.x - 1);
            assert_eq!(handle.width, 2);
            assert!(handle.contains((dock.x, y).into()));
            assert_eq!(
                harness.app.layout.hover_hit(Some((handle.x, y))),
                Some(handle)
            );

            let gap = handle.x;
            let cell = |harness: &Harness, x| {
                let buffer = harness.terminal.backend().buffer();
                (buffer[(x, y)].symbol().to_string(), buffer[(x, y)].fg)
            };
            let p = theme::current();
            // 激活态右栏：gap 列保持干净留白（无双竖线套娃），dock.x 为品牌色单细竖线。
            assert_eq!(cell(&harness, gap).0, " ");
            assert_eq!(
                cell(&harness, dock.x),
                (resize_line_glyph().to_string(), p.accent_brand)
            );

            // 焦点切回左侧主区：右栏竖线退为暗灰单细线，一眼分辨失焦态。
            ctrl(&mut harness, '\\');
            harness.draw_projection();
            assert_eq!(cell(&harness, gap).0, " ");
            assert_eq!(
                cell(&harness, dock.x),
                (resize_line_glyph().to_string(), p.gray_dim)
            );

            // 鼠标悬停在抓手（gap 或 dock.x）：gap 仍为空白，dock.x 提粗为品牌色抓手竖线，且不夺焦。
            mouse(&mut harness, gap, y, MouseEventKind::Moved);
            harness.draw_projection();
            assert_eq!(harness.app.layout.dock.focus, PaneFocus::Main);
            assert_eq!(cell(&harness, gap).0, " ");
            assert_eq!(
                cell(&harness, dock.x),
                (glyphs::accent_bar().to_string(), p.accent_brand)
            );

            mouse(&mut harness, 2, y, MouseEventKind::Moved);
            harness.draw_projection();
            assert_eq!(
                cell(&harness, dock.x),
                (resize_line_glyph().to_string(), p.gray_dim)
            );

            // 拖拽抓手调宽：全程单粗竖线、无双竖线。
            mouse(
                &mut harness,
                dock.x,
                y,
                MouseEventKind::Down(MouseButton::Left),
            );
            mouse(
                &mut harness,
                dock.x - 8,
                y,
                MouseEventKind::Drag(MouseButton::Left),
            );
            harness.draw_projection();
            let dragged = harness.app.layout.dock.geometry.unwrap().dock;
            assert!(harness.app.layout.dock.dragging);
            assert_eq!(cell(&harness, dragged.x - 1).0, " ");
            assert_eq!(
                cell(&harness, dragged.x),
                (glyphs::accent_bar().to_string(), p.accent_brand)
            );
        }

        #[test]
        fn active_focus_visibly_distinguishes_main_and_dock_and_ignores_hover() {
            let mut harness = workbench();
            harness
                .app
                .application
                .as_ref()
                .unwrap()
                .set_permission_mode(PermissionMode::FullAccess)
                .unwrap();
            harness.draw_projection();
            let p = theme::current();
            let dock = harness.app.layout.dock.geometry.unwrap().dock;
            let input_x = harness.app.input_area.x;
            let input_y = harness.app.input_area.y;

            // Dock 激活态：即使 FullAccess 模式，左输入框边框也柔暗为 prompt_border；右竖线亮品牌色；
            // 主底栏只呈其余快捷键（不含已放在右栏底部的选择/打开/返回）。
            assert_eq!(harness.app.layout.dock.focus, PaneFocus::Dock);
            assert_eq!(
                harness.terminal.backend().buffer()[(input_x, input_y)].fg,
                p.prompt_border
            );
            assert_eq!(
                harness.terminal.backend().buffer()[(dock.x, dock.y + 2)].fg,
                p.accent_brand
            );
            let main_bar_hints = harness.app.workbench_shortcuts();
            assert!(main_bar_hints.iter().any(|h| h.key == "Tab"));
            assert!(
                main_bar_hints
                    .iter()
                    .all(|h| h.key != "↑/↓" && h.key != "Esc")
            );

            // 鼠标悬停到主区或回主区滚轮均不夺焦。
            let main = harness.app.layout.dock.geometry.unwrap().main;
            mouse(&mut harness, 4, 4, MouseEventKind::Moved);
            wheel(&mut harness, main, MouseEventKind::ScrollUp);
            assert_eq!(harness.app.layout.dock.focus, PaneFocus::Dock);

            // 显式点击主区激活 Main：FullAccess 输入框边框亮起 accent_warning，右竖线退暗 gray_dim。
            mouse(&mut harness, 4, 4, MouseEventKind::Down(MouseButton::Left));
            harness.draw_projection();
            assert_eq!(harness.app.layout.dock.focus, PaneFocus::Main);
            assert_eq!(
                harness.terminal.backend().buffer()[(input_x, input_y)].fg,
                p.accent_warning
            );
            assert_eq!(
                harness.terminal.backend().buffer()[(dock.x, dock.y + 2)].fg,
                p.gray_dim
            );

            // 鼠标悬停到右栏也不夺焦，只有显式点击右栏内容才重新激活 Dock。
            mouse(&mut harness, dock.x + 4, dock.y + 4, MouseEventKind::Moved);
            assert_eq!(harness.app.layout.dock.focus, PaneFocus::Main);
            mouse(
                &mut harness,
                dock.x + 4,
                dock.y + 4,
                MouseEventKind::Down(MouseButton::Left),
            );
            assert_eq!(harness.app.layout.dock.focus, PaneFocus::Dock);
        }

        #[test]
        fn standalone_tools_open_as_centered_modals_not_docked() {
            let mut harness = workbench();
            // 四个伴读视图（0=轮次、3=计划、4=变更、2=额度）在宽屏下全部停靠右侧。
            for tab in [0, 3, 4, 2] {
                harness.app.select_workbench_tab(tab);
                assert!(harness.app.workbench_docked(), "tab {tab} must stay docked");
                assert!(!harness.app.workbench_is_modal());
            }
            // 四个独立重型/低频工具（1=队列、5=审计、6=回退、7=子代理）始终走居中模态。
            for tab in [1, 5, 6, 7] {
                harness.app.select_workbench_tab(tab);
                assert!(
                    !harness.app.workbench_docked(),
                    "standalone tool tab {tab} must not dock"
                );
                assert!(harness.app.workbench_is_modal());
            }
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
            let before = harness.app.workbench.as_ref().unwrap().selected_row();
            harness.key(KeyCode::Down);
            assert_eq!(
                harness.app.workbench.as_ref().unwrap().selected_row(),
                before + 1
            );
            harness.key(KeyCode::Esc);
            assert!(harness.app.workbench.is_some());
            assert!(!harness.app.workbench_docked());
            assert_eq!(harness.app.layout.dock.focus, PaneFocus::Main);
            // Ctrl+B 默认键位已随可自定义键位体系移除（eaa2dbcd）；
            // 停靠动作经 toggle_dock 入轨，焦点路由仍是本测主语。
            harness.app.toggle_dock();
            assert!(harness.app.workbench_docked());
            assert_eq!(
                harness.app.workbench.as_ref().unwrap().selected_row(),
                before + 1
            );
        }

        #[test]
        fn centered_settings_owns_keys_and_wheel_over_the_dock() {
            let mut harness = workbench();
            let geometry = harness.app.layout.dock.geometry.unwrap();
            ctrl(&mut harness, '\\');
            harness.app.open_settings();
            harness.draw_projection();
            let before = harness.app.workbench.as_ref().unwrap().selected_row();
            ctrl(&mut harness, 'b');
            wheel(&mut harness, geometry.dock, MouseEventKind::ScrollDown);
            assert!(harness.app.settings.is_some());
            assert!(harness.app.workbench_docked());
            assert_eq!(
                harness.app.workbench.as_ref().unwrap().selected_row(),
                before
            );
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
            let before = harness.app.workbench.as_ref().unwrap().selected_row();
            wheel(&mut harness, geometry.dock, MouseEventKind::ScrollDown);
            assert_eq!(harness.app.layout.dock.focus, PaneFocus::Main);
            let selected = harness.app.workbench.as_ref().unwrap().selected_row();
            assert!(selected > before);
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
