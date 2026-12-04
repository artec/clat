//! 全屏块查看器。关闭时把打开前的对话滚动偏移交还调用方。
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};

use crate::tui::popup;
use crate::tui::theme;

#[derive(Clone, Debug)]
pub(super) struct Viewer {
    text: String,
    scroll: usize,
    raw: bool,
    numbers: bool,
    saved: usize,
    viewport: std::cell::Cell<(u16, u16)>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum ViewerEvent {
    Ignored,
    Copied(String),
    Closed(usize),
}

impl Viewer {
    pub(super) fn open(text: impl Into<String>, saved: usize) -> Self {
        Self {
            text: text.into(),
            scroll: 0,
            raw: false,
            numbers: false,
            saved,
            viewport: std::cell::Cell::new((0, 0)),
        }
    }

    pub(super) fn note_viewport(&self, width: u16, height: u16) {
        self.viewport.set((width, height));
    }

    pub(super) fn scroll_offset(&self) -> usize {
        self.scroll
    }

    pub(super) fn scroll_by(&mut self, delta: isize) {
        if delta < 0 {
            self.scroll = self.scroll.saturating_sub(delta.unsigned_abs());
        } else {
            self.scroll = self.scroll.saturating_add(delta as usize);
        }
    }

    pub(super) fn on_key(&mut self, code: KeyCode) -> ViewerEvent {
        match code {
            KeyCode::Esc => ViewerEvent::Closed(self.saved),
            KeyCode::Char('r') => {
                self.raw = !self.raw;
                ViewerEvent::Ignored
            }
            KeyCode::Char('n') => {
                self.numbers = !self.numbers;
                ViewerEvent::Ignored
            }
            KeyCode::Char('c') => ViewerEvent::Copied(self.text.clone()),
            KeyCode::Down | KeyCode::Char('j') => {
                self.scroll = self.scroll.saturating_add(1);
                ViewerEvent::Ignored
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.scroll = self.scroll.saturating_sub(1);
                ViewerEvent::Ignored
            }
            KeyCode::PageDown => {
                self.scroll = self.scroll.saturating_add(8);
                ViewerEvent::Ignored
            }
            KeyCode::PageUp => {
                self.scroll = self.scroll.saturating_sub(8);
                ViewerEvent::Ignored
            }
            KeyCode::Home => {
                self.scroll = 0;
                ViewerEvent::Ignored
            }
            KeyCode::End => {
                self.scroll = usize::MAX;
                ViewerEvent::Ignored
            }
            _ => ViewerEvent::Ignored,
        }
    }

    pub(super) fn visible_lines(&self) -> Vec<String> {
        let rows = self.display_rows();
        let height = usize::from(self.viewport.get().1).max(1);
        let start = self.scroll.min(rows.len().saturating_sub(height));
        rows.into_iter().skip(start).take(height).collect()
    }

    fn display_rows(&self) -> Vec<String> {
        let width = usize::from(self.viewport.get().0);
        let source = self.source_text(width);
        let logical: Vec<String> = source.split('\n').map(str::to_owned).collect();
        if width == 0 {
            return numbered(&logical, self.numbers);
        }
        let mut rows = Vec::new();
        for (index, line) in logical.iter().enumerate() {
            let shown = if self.numbers {
                format!("{:>4} {line}", index + 1)
            } else {
                line.clone()
            };
            rows.extend(crate::tui::popup::wrap_text(&shown, width.max(1)));
        }
        rows
    }

    fn source_text(&self, width: usize) -> String {
        if self.raw {
            return self.text.clone();
        }
        let width = if width == 0 { 200 } else { width };
        rendered_markdown(&self.text, width)
    }
}

fn numbered(lines: &[String], numbers: bool) -> Vec<String> {
    lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            if numbers {
                format!("{:>4} {line}", index + 1)
            } else {
                line.clone()
            }
        })
        .collect()
}

fn rendered_markdown(text: &str, width: usize) -> String {
    super::markdown::render_markdown(text, width)
        .into_iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

impl super::App {
    pub(super) fn handle_block_chrome_key(&mut self, key: KeyEvent) -> bool {
        if self.viewer_key(key) {
            return true;
        }
        self.block_focus_key(key)
    }

    fn viewer_key(&mut self, key: KeyEvent) -> bool {
        let Some(viewer) = self.layout.viewer.as_mut() else {
            return false;
        };
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return true;
        }
        match viewer.on_key(key.code) {
            ViewerEvent::Closed(saved) => {
                self.layout.viewer = None;
                self.conversation_scroll_from_bottom = saved;
                true
            }
            ViewerEvent::Copied(text) => {
                self.copy_block_text(&text);
                true
            }
            ViewerEvent::Ignored => true,
        }
    }

    fn block_focus_key(&mut self, key: KeyEvent) -> bool {
        let alt = key.modifiers == KeyModifiers::ALT;
        let focused = self.layout.block_focus.is_some();
        match key.code {
            KeyCode::Down | KeyCode::Char('j') if alt => self.nudge_block(1),
            KeyCode::Up | KeyCode::Char('k') if alt => self.nudge_block(-1),
            KeyCode::Char('j') | KeyCode::Char('k') if focused && key.modifiers.is_empty() => {
                self.nudge_block(if key.code == KeyCode::Char('j') {
                    1
                } else {
                    -1
                });
                true
            }
            KeyCode::Enter if focused && key.modifiers.is_empty() => {
                self.open_focused_block();
                true
            }
            KeyCode::Char('c') if focused && key.modifiers.is_empty() => {
                self.copy_focused_block();
                true
            }
            KeyCode::Esc if focused => {
                self.layout.block_focus = None;
                true
            }
            KeyCode::Char(_) if focused && key.modifiers.is_empty() => {
                self.layout.block_focus = None;
                false
            }
            _ => false,
        }
    }

    fn nudge_block(&mut self, delta: isize) -> bool {
        let width = super::selection::conversation_wrap_width(self.conversation_area).max(1);
        let spans = self.conversation.block_spans(width, self.card_visibility);
        let next = super::scrollback::next_focus(&spans, self.layout.block_focus, delta);
        self.layout.block_focus = next;
        if let Some(index) = next
            && let Some(span) = spans.iter().find(|span| span.index == index)
        {
            self.reveal_block(span);
        }
        next.is_some()
    }

    fn reveal_block(&mut self, span: &super::scrollback::BlockSpan) {
        let visible = self.conversation_visible_rows().max(1);
        let total = self
            .conversation_rows
            .max(self.conversation.total_lines(self.card_visibility));
        let max_start = total.saturating_sub(visible);
        let view = max_start.saturating_sub(self.conversation_scroll_from_bottom.min(max_start));
        let start = super::scrollback::reveal_start(span.start, span.end, view, visible);
        self.conversation_scroll_from_bottom = max_start.saturating_sub(start);
    }

    pub(super) fn open_focused_block(&mut self) {
        let Some(index) = self.layout.block_focus else {
            return;
        };
        let saved = self.conversation_scroll_from_bottom;
        let text = self.conversation.block_plain(index);
        self.layout.viewer = Some(Viewer::open(text, saved));
    }

    pub(super) fn copy_focused_block(&mut self) {
        let Some(index) = self.layout.block_focus else {
            return;
        };
        let text = self.conversation.block_plain(index);
        self.copy_block_text(&text);
    }

    fn copy_block_text(&mut self, text: &str) {
        let count = text.chars().count();
        if self.copy_text_to_clipboard(text) {
            self.flash_message(
                clat_core::client_ports::presentation::UiMessage::new(
                    "tui.message_copied_value_chars",
                )
                .arg("count", count.to_string()),
            );
        }
    }

    pub(super) fn paint_block_viewer(&self, frame: &mut Frame, area: Rect) {
        let Some(viewer) = self.layout.viewer.as_ref() else {
            return;
        };
        let rect = viewer_rect(area);
        let title = self.locale.text("tui.block_viewer_title");
        let hint = self.locale.text("tui.block_viewer_hint");
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(1), Constraint::Length(1)])
            .split(rect.inner(ratatui::layout::Margin::new(1, 1)));
        frame.render_widget(ratatui::widgets::Clear, rect);
        frame.render_widget(popup::modal_block(title, false), rect);
        fill_viewer_surface(frame, chunks[0]);
        viewer.note_viewport(chunks[0].width, chunks[0].height);
        let lines: Vec<Line<'static>> = viewer
            .visible_lines()
            .into_iter()
            .map(|row| Line::from(Span::raw(row)))
            .collect();
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), chunks[0]);
        frame.render_widget(
            Line::from(hint)
                .centered()
                .style(theme::chrome_caption(false)),
            chunks[1],
        );
    }
}

fn fill_viewer_surface(frame: &mut Frame, area: Rect) {
    let block = super::scrollback::BlockOutput {
        lines: Vec::new(),
        accent: None,
        background: super::scrollback::BlockBackground::Sunken,
        vpad_top: false,
        vpad_bottom: false,
        foldable: false,
        enlargeable: false,
    };
    super::scrollback::paint_block(frame.buffer_mut(), area, &block, 1);
}

fn viewer_rect(area: Rect) -> Rect {
    let width = (area.width * 9 / 10).max(8).min(area.width);
    let height = (area.height * 9 / 10).max(4).min(area.height);
    Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_viewer_scrolls_toggles_raw_and_restores_transcript_position() {
        let mut viewer = Viewer::open("alpha\nbeta\ngamma\ndelta", 12);
        assert_eq!(viewer.saved, 12);
        assert!(viewer.on_key(KeyCode::Char('r')) == ViewerEvent::Ignored);
        assert!(viewer.raw);
        assert_eq!(viewer.on_key(KeyCode::Down), ViewerEvent::Ignored);
        assert_eq!(viewer.scroll_offset(), 1);
        assert_eq!(viewer.on_key(KeyCode::PageDown), ViewerEvent::Ignored);
        assert!(viewer.scroll >= 8);
        let fresh = Viewer::open("alpha\nbeta\ngamma\ndelta", 12);
        fresh.note_viewport(20, 2);
        assert!(fresh.visible_lines().join("\n").contains("alpha"));
        viewer.on_key(KeyCode::Char('n'));
        let mut markdown = Viewer::open("# Title\n\talpha\nbeta", 0);
        markdown.note_viewport(40, 6);
        let rendered = markdown.visible_lines().join("\n");
        assert!(rendered.contains("Title"), "{rendered}");
        assert!(!rendered.contains("# Title"), "{rendered}");
        markdown.on_key(KeyCode::Char('r'));
        let raw = markdown.visible_lines().join("\n");
        assert!(raw.contains("# Title"), "{raw}");
        assert!(raw.contains('\t'), "{raw}");
        let mut long = Viewer::open(format!("{}\nTAIL", "x".repeat(40)), 0);
        long.note_viewport(10, 2);
        long.on_key(KeyCode::End);
        let tail = long.visible_lines();
        assert!(
            tail.last().is_some_and(|row| row.contains("TAIL")),
            "{tail:?}"
        );
        match viewer.on_key(KeyCode::Char('c')) {
            ViewerEvent::Copied(text) => assert_eq!(text, "alpha\nbeta\ngamma\ndelta"),
            other => panic!("expected copy, got {other:?}"),
        }
        match viewer.on_key(KeyCode::Esc) {
            ViewerEvent::Closed(saved) => assert_eq!(saved, 12),
            other => panic!("expected close, got {other:?}"),
        }
    }
}
