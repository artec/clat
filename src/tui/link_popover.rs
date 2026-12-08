//! 点击文档或网页链接后锚定在链接正下方（底部不足时翻到正上方）的确认弹框。
//! 支持键盘 ←/→/Tab/Enter/Esc、鼠标悬停与点击，以及文档内置 `BlockViewer` 预览。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Padding, Paragraph};
use unicode_width::UnicodeWidthStr;

use super::{App, UiMessage, block_viewer, glyphs, osc8, popup, theme};

const POPOVER_HEIGHT: u16 = 5;
const MAX_PREVIEW_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) enum LinkAction {
    Open,
    Preview,
    Copy,
    Close,
}

#[derive(Clone, Debug)]
pub(in crate::tui) struct LinkPopover {
    pub(in crate::tui) url: Arc<str>,
    pub(in crate::tui) file_path: Option<PathBuf>,
    previewable: bool,
    pub(in crate::tui) anchor: Rect,
    pub(in crate::tui) selected: usize,
    pub(in crate::tui) area: Rect,
    pub(in crate::tui) buttons: Vec<(Rect, LinkAction)>,
}

impl LinkPopover {
    pub(in crate::tui) fn open(url: Arc<str>, anchor: Rect) -> Self {
        let file_path = osc8::file_path_from_url(&url);
        let previewable = file_path
            .as_deref()
            .is_some_and(is_previewable_document_path);
        Self {
            url,
            file_path,
            previewable,
            anchor,
            selected: 0,
            area: Rect::default(),
            buttons: Vec::new(),
        }
    }

    pub(in crate::tui) fn actions(&self) -> &'static [LinkAction] {
        if self.previewable {
            &[
                LinkAction::Open,
                LinkAction::Preview,
                LinkAction::Copy,
                LinkAction::Close,
            ]
        } else {
            &[LinkAction::Open, LinkAction::Copy, LinkAction::Close]
        }
    }

    pub(in crate::tui) fn selected_action(&self) -> LinkAction {
        let actions = self.actions();
        actions[self.selected.min(actions.len() - 1)]
    }

    pub(in crate::tui) fn move_selection(&mut self, delta: isize) {
        let len = self.actions().len();
        if len == 0 {
            return;
        }
        let next = (self.selected as isize + delta).rem_euclid(len as isize) as usize;
        self.selected = next;
    }

    pub(in crate::tui) fn display_target(&self) -> String {
        self.file_path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| self.url.to_string())
    }

    pub(in crate::tui) fn copy_payload(&self) -> String {
        self.display_target()
    }

    pub(in crate::tui) fn rect_for(&self, bounds: Rect) -> Rect {
        if bounds.width < 14 || bounds.height < 3 {
            return Rect::default();
        }
        let height = POPOVER_HEIGHT.min(bounds.height);
        let below = self.anchor.y.saturating_add(1);
        let y = if below.saturating_add(height) <= bounds.bottom() && below >= bounds.y {
            below
        } else if self.anchor.y >= bounds.y.saturating_add(height) {
            self.anchor.y.saturating_sub(height)
        } else {
            bounds.bottom().saturating_sub(height).max(bounds.y)
        };
        // 左右各留 1 列呼吸边距，与会话正文缩进自然对齐。
        Rect::new(
            bounds.x.saturating_add(1),
            y,
            bounds.width.saturating_sub(2),
            height,
        )
    }
}

fn is_previewable_document_path(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase());
    !matches!(
        ext.as_deref(),
        Some(
            "png"
                | "jpg"
                | "jpeg"
                | "gif"
                | "webp"
                | "bmp"
                | "ico"
                | "icns"
                | "tiff"
                | "tif"
                | "heic"
                | "pdf"
                | "zip"
                | "tar"
                | "gz"
                | "tgz"
                | "bz2"
                | "xz"
                | "7z"
                | "rar"
                | "dmg"
                | "pkg"
                | "exe"
                | "dll"
                | "dylib"
                | "so"
                | "a"
                | "o"
                | "wasm"
                | "mp3"
                | "mp4"
                | "mov"
                | "wav"
                | "avi"
                | "mkv"
                | "flac"
                | "ogg"
                | "ttf"
                | "otf"
                | "woff"
                | "woff2"
                | "sqlite"
                | "db"
                | "class"
                | "jar"
                | "pyc"
        )
    )
}

fn is_markdown_path(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase());
    matches!(ext.as_deref(), Some("md" | "markdown" | "mdx"))
}

fn action_label(
    action: LinkAction,
    locale: clat_core::client_ports::presentation::LocaleContext,
) -> String {
    let text = match action {
        LinkAction::Open => locale.text("tui.link_action_open"),
        LinkAction::Preview => locale.text("tui.link_action_preview"),
        LinkAction::Copy => locale.text("tui.link_action_copy"),
        LinkAction::Close => "Esc",
    };
    format!("[{text}]")
}

impl App {
    pub(super) fn open_link_popover(&mut self, anchor: Rect, url: Arc<str>) {
        self.layout.link_popover = Some(LinkPopover::open(url, anchor));
    }

    pub(super) fn close_link_popover(&mut self) {
        self.layout.link_popover = None;
    }

    pub(super) fn handle_link_popover_key(&mut self, key: KeyEvent) -> bool {
        if self.layout.link_popover.is_none() {
            return false;
        }
        let ctrl_or_alt = key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        match key.code {
            KeyCode::Esc => {
                self.close_link_popover();
            }
            KeyCode::Left | KeyCode::BackTab if !ctrl_or_alt => {
                if let Some(popover) = self.layout.link_popover.as_mut() {
                    popover.move_selection(-1);
                }
            }
            KeyCode::Char('h' | 'H') if !ctrl_or_alt => {
                if let Some(popover) = self.layout.link_popover.as_mut() {
                    popover.move_selection(-1);
                }
            }
            KeyCode::Right | KeyCode::Tab if !ctrl_or_alt => {
                if let Some(popover) = self.layout.link_popover.as_mut() {
                    popover.move_selection(1);
                }
            }
            KeyCode::Char('l' | 'L') if !ctrl_or_alt => {
                if let Some(popover) = self.layout.link_popover.as_mut() {
                    popover.move_selection(1);
                }
            }
            KeyCode::Enter | KeyCode::Char(' ') if !ctrl_or_alt => {
                if let Some(action) = self
                    .layout
                    .link_popover
                    .as_ref()
                    .map(LinkPopover::selected_action)
                {
                    self.execute_link_popover_action(action);
                }
            }
            _ => {}
        }
        true
    }

    pub(super) fn handle_link_popover_mouse(&mut self, mouse: &MouseEvent) -> bool {
        let Some(popover) = self.layout.link_popover.as_mut() else {
            return false;
        };
        let point = (mouse.column, mouse.row).into();
        match mouse.kind {
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                self.layout.link_popover = None;
                false
            }
            MouseEventKind::Moved => {
                if let Some(index) = popover
                    .buttons
                    .iter()
                    .position(|(rect, _)| rect.contains(point))
                {
                    popover.selected = index;
                }
                false
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some((_, action)) = popover
                    .buttons
                    .iter()
                    .find(|(rect, _)| rect.contains(point))
                    .copied()
                {
                    self.execute_link_popover_action(action);
                    return true;
                }
                if popover.area.contains(point) {
                    return true;
                }
                // 点在弹框外：关闭弹框；若恰好点在另一个链接上，交回普通点击管线立即切换。
                self.layout.link_popover = None;
                let on_other_link = self
                    .layout
                    .links
                    .iter()
                    .any(|(rect, _)| rect.contains(point));
                !on_other_link
            }
            MouseEventKind::Drag(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left) => {
                popover.area.contains(point)
            }
            _ => false,
        }
    }

    pub(super) fn execute_link_popover_action(&mut self, action: LinkAction) {
        let Some(popover) = self.layout.link_popover.take() else {
            return;
        };
        match action {
            LinkAction::Open => {
                self.open_transcript_url(&popover.url);
            }
            LinkAction::Preview => {
                if let Some(path) = popover.file_path {
                    self.preview_link_file(&path);
                }
            }
            LinkAction::Copy => {
                let payload = popover.copy_payload();
                if self.copy_text_to_clipboard(&payload) {
                    let key = if popover.file_path.is_some() {
                        "tui.link_path_copied"
                    } else {
                        "tui.link_copied"
                    };
                    self.flash_message(UiMessage::new(key));
                } else {
                    self.flash_message(UiMessage::new("tui.copy_failed"));
                }
            }
            LinkAction::Close => {}
        }
    }

    fn preview_link_file(&mut self, path: &Path) {
        let Ok(meta) = std::fs::metadata(path) else {
            self.flash_message(UiMessage::new("tui.link_preview_failed"));
            return;
        };
        if !meta.is_file() {
            self.flash_message(UiMessage::new("tui.link_preview_failed"));
            return;
        }
        if meta.len() > MAX_PREVIEW_BYTES {
            self.flash_message(UiMessage::new("tui.link_preview_too_large"));
            return;
        }
        let Ok(bytes) = std::fs::read(path) else {
            self.flash_message(UiMessage::new("tui.link_preview_failed"));
            return;
        };
        if bytes.contains(&0) {
            self.flash_message(UiMessage::new("tui.link_preview_binary"));
            return;
        }
        let Ok(text) = String::from_utf8(bytes) else {
            self.flash_message(UiMessage::new("tui.link_preview_binary"));
            return;
        };
        let title = path
            .strip_prefix(self.link_root())
            .ok()
            .filter(|rel| !rel.as_os_str().is_empty())
            .map(|rel| rel.display().to_string())
            .unwrap_or_else(|| path.display().to_string());
        let saved = self.conversation_scroll_from_bottom;
        let mut viewer = block_viewer::Viewer::open_titled(title, text, saved);
        viewer.set_markdown(is_markdown_path(path));
        self.layout.viewer = Some(viewer);
    }

    pub(super) fn paint_link_popover(&mut self, frame: &mut Frame) {
        let bounds = self.link_popover_bounds(frame.area());
        let locale = self.locale;
        let Some(popover) = self.layout.link_popover.as_mut() else {
            return;
        };
        let rect = popover.rect_for(bounds);
        popover.area = rect;
        popover.buttons.clear();
        if rect.is_empty() {
            return;
        }
        // 遮挡底层链接，防止悬停、手形指针或 OSC 8 从弹框下方透出。
        osc8::occlude_rect(rect);

        let palette = theme::current();
        let canvas_style = if palette.is_bandless() {
            Style::default()
        } else {
            Style::default().bg(palette.bg_base)
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(glyphs::border_type())
            .padding(Padding::horizontal(1))
            .border_style(canvas_style.fg(palette.modal_border))
            .style(canvas_style.fg(palette.text_primary));
        frame.render_widget(Clear, rect);
        frame.render_widget(block.clone(), rect);

        let inner = block.inner(rect);
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        let lines = build_popover_lines(popover, inner, locale, palette, canvas_style);
        frame.render_widget(
            Paragraph::new(lines).style(canvas_style.fg(palette.text_primary)),
            inner,
        );
    }

    fn link_popover_bounds(&self, area: Rect) -> Rect {
        if self.viewer_active() {
            Rect::new(
                area.x.saturating_add(1),
                area.y.saturating_add(1),
                area.width.saturating_sub(2),
                area.height.saturating_sub(3),
            )
        } else {
            self.conversation_area
        }
    }
}

fn build_popover_lines(
    popover: &mut LinkPopover,
    inner: Rect,
    locale: clat_core::client_ports::presentation::LocaleContext,
    palette: theme::Palette,
    canvas_style: Style,
) -> Vec<Line<'static>> {
    let prompt_key = if popover.file_path.is_some() {
        "tui.link_open_file_prompt"
    } else {
        "tui.link_open_url_prompt"
    };
    let prompt = popup::truncate_display_width(locale.text(prompt_key), inner.width as usize);
    let target = popup::truncate_display_width(&popover.display_target(), inner.width as usize);

    let mut lines = Vec::with_capacity(3);
    lines.push(Line::from(Span::styled(
        prompt,
        canvas_style.fg(palette.text_primary),
    )));
    if inner.height >= 2 {
        lines.push(Line::from(Span::styled(
            target,
            canvas_style.fg(palette.text_secondary),
        )));
    }
    if inner.height >= 3 {
        lines.push(build_popover_buttons(
            popover,
            inner,
            locale,
            palette,
            canvas_style,
        ));
    }
    lines
}

fn build_popover_buttons(
    popover: &mut LinkPopover,
    inner: Rect,
    locale: clat_core::client_ports::presentation::LocaleContext,
    palette: theme::Palette,
    canvas_style: Style,
) -> Line<'static> {
    let button_y = inner.y.saturating_add(2);
    let mut spans = Vec::new();
    let mut cursor_x = inner.x;
    for (index, &action) in popover.actions().iter().enumerate() {
        if index > 0 {
            spans.push(Span::styled(" ", canvas_style));
            cursor_x = cursor_x.saturating_add(1);
        }
        let label = action_label(action, locale);
        let width = UnicodeWidthStr::width(label.as_str()) as u16;
        if cursor_x.saturating_add(width) > inner.right() {
            break;
        }
        let style = if index == popover.selected {
            canvas_style
                .fg(palette.text_primary)
                .add_modifier(Modifier::BOLD)
        } else {
            canvas_style.fg(palette.gray_bright)
        };
        spans.push(Span::styled(label, style));
        popover
            .buttons
            .push((Rect::new(cursor_x, button_y, width, 1), action));
        cursor_x = cursor_x.saturating_add(width);
    }
    Line::from(spans)
}

#[cfg(all(test, feature = "runtime-tests"))]
mod tests {
    use super::*;
    use crate::tui::UiEvent;
    use crate::tui::snapshot_tests::Harness;
    use crossterm::event::Event;

    #[test]
    fn clicking_document_link_opens_anchored_popover_with_preview_and_occludes_underneath() {
        let mut harness = Harness::trusted("link-popover", 100, 24);
        let root = harness.app.project.root().to_path_buf();
        std::fs::create_dir_all(root.join("docs/research")).unwrap();
        std::fs::write(
            root.join("docs/research/report.md"),
            b"# Report Title\n\nBody text here.",
        )
        .unwrap();
        harness
            .app
            .conversation
            .push_assistant_for_test("结果见 docs/research/report.md，详情见下。");
        harness.draw_projection();

        let (link_rect, _) = harness
            .app
            .layout
            .links
            .iter()
            .find(|(_, target)| target.ends_with("/docs/research/report.md"))
            .expect("bare project file link")
            .clone();

        // 左键单击链接 → 在链接正下方弹出确认框，而非直接跳出。
        for kind in [
            MouseEventKind::Down(MouseButton::Left),
            MouseEventKind::Up(MouseButton::Left),
        ] {
            harness.event(UiEvent::Terminal(Event::Mouse(MouseEvent {
                kind,
                column: link_rect.x,
                row: link_rect.y,
                modifiers: KeyModifiers::NONE,
            })));
        }
        harness.draw_projection();

        let popover = harness
            .app
            .layout
            .link_popover
            .as_ref()
            .expect("link popover opened");
        assert_eq!(
            popover.area.y,
            link_rect.y + 1,
            "anchored directly below link"
        );
        assert_eq!(
            popover.actions(),
            &[
                LinkAction::Open,
                LinkAction::Preview,
                LinkAction::Copy,
                LinkAction::Close
            ]
        );
        assert_eq!(popover.buttons.len(), 4);
        assert!(
            popover.area.x > harness.app.conversation_area.x,
            "popover keeps a left margin inside conversation area"
        );
        assert_eq!(
            popover.buttons[0].0.x,
            popover.area.x + 2,
            "border + 1-cell horizontal padding before first button"
        );
        let buf = harness.terminal.backend().buffer();
        let corner = if super::glyphs::legacy() {
            "┌"
        } else {
            "╭"
        };
        assert_eq!(buf[(popover.area.x, popover.area.y)].symbol(), corner);
        assert_eq!(
            buf[(popover.area.x + 1, popover.area.y + 1)].bg,
            theme::current().bg_base,
            "popover uses transparent canvas background instead of dark panel fill"
        );

        // 右移一次选中 [预览] 并回车 → 打开 BlockViewer 预览该文档。
        harness.event(UiEvent::Terminal(Event::Key(KeyEvent::new(
            KeyCode::Right,
            KeyModifiers::NONE,
        ))));
        harness.event(UiEvent::Terminal(Event::Key(KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::NONE,
        ))));
        assert!(harness.app.layout.link_popover.is_none());
        assert!(
            harness.app.layout.viewer.is_some(),
            "Preview should open document in BlockViewer"
        );
    }

    #[test]
    fn popover_flips_above_near_bottom_and_omits_preview_for_web_urls() {
        let popover = LinkPopover::open("https://example.com/docs".into(), Rect::new(4, 18, 12, 1));
        assert_eq!(
            popover.actions(),
            &[LinkAction::Open, LinkAction::Copy, LinkAction::Close]
        );
        let bounds = Rect::new(2, 2, 80, 18); // bottom = 20, below = 19 -> 19 + 5 > 20
        let placed = popover.rect_for(bounds);
        assert_eq!(
            placed.y, 13,
            "flips directly above anchor when below overflows"
        );
        assert_eq!(placed.bottom(), 18);
    }
}
