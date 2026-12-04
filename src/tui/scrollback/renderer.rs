use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::Line;

use super::layout::HorizontalLayout;
use super::types::{BlockBackground, BlockLine, BlockOutput, Selectable};
use crate::tui::theme;

pub(super) fn surface_color(background: BlockBackground) -> Option<ratatui::style::Color> {
    let palette = theme::current();
    if palette.is_bandless() {
        return None;
    }
    match background {
        BlockBackground::None => None,
        BlockBackground::Elevated => Some(palette.bg_light),
        BlockBackground::Sunken => Some(palette.bg_dark),
    }
}

pub(in crate::tui) fn paint_block(buffer: &mut Buffer, area: Rect, block: &BlockOutput, pad: u16) {
    let layout = HorizontalLayout::new(area, pad);
    let fill = surface_color(block.background);
    if let Some(color) = fill {
        fill_rect(buffer, layout_rect(&layout), color);
    }
    let top = u16::from(block.vpad_top);
    let bottom = area.bottom().saturating_sub(u16::from(block.vpad_bottom));
    for (index, line) in block.lines.iter().enumerate() {
        let y = area.y.saturating_add(top).saturating_add(index as u16);
        if y >= bottom || (block.foldable && matches!(line.selectable, Selectable::None)) {
            continue;
        }
        paint_line(buffer, &layout, y, line);
    }
    if let Some(accent) = block
        .accent
        .filter(|_| block.enlargeable || !block.foldable)
    {
        paint_accent(buffer, &layout, accent.animated);
    }
}

pub(in crate::tui) fn copy_lines(text: &str) -> String {
    plain_text(&[
        BlockLine {
            content: Line::from(""),
            background: None,
            bg_start_col: 0,
            selectable: Selectable::default(),
        },
        BlockLine {
            content: Line::from("┃"),
            background: None,
            bg_start_col: 0,
            selectable: Selectable::None,
        },
        BlockLine {
            content: Line::from(text.to_owned()),
            background: None,
            bg_start_col: 0,
            selectable: Selectable::Spans(0..1),
        },
    ])
}

fn paint_accent(buffer: &mut Buffer, layout: &HorizontalLayout, animated: bool) {
    let style = accent_style(animated);
    for y in layout.accent.y..layout.accent.bottom() {
        let Some(cell) = buffer.cell_mut((layout.accent.x, y)) else {
            continue;
        };
        if let Some(fg) = style.fg {
            cell.set_fg(fg);
        }
        cell.set_symbol("┃");
    }
}

fn layout_rect(layout: &HorizontalLayout) -> Rect {
    Rect {
        x: layout.accent.x,
        y: layout.accent.y,
        width: layout.entry_width(),
        height: layout.accent.height,
    }
}

fn fill_rect(buffer: &mut Buffer, area: Rect, color: ratatui::style::Color) {
    for x in area.x..area.right() {
        for y in area.y..area.bottom() {
            if let Some(cell) = buffer.cell_mut((x, y)) {
                cell.set_bg(color);
            }
        }
    }
}

fn paint_line(buffer: &mut Buffer, layout: &HorizontalLayout, y: u16, line: &BlockLine) {
    if let Some(color) = line.background {
        let start = layout.content.x.saturating_add(line.bg_start_col);
        for x in start..layout.content.right() {
            if let Some(cell) = buffer.cell_mut((x, y)) {
                cell.set_bg(color);
            }
        }
    }
    buffer.set_line(layout.content.x, y, &line.content, layout.content.width);
}

pub(super) fn plain_text(lines: &[BlockLine]) -> String {
    let mut out = String::new();
    for line in lines {
        let Some(text) = selectable_text(line) else {
            continue;
        };
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&text);
    }
    out
}

fn selectable_text(line: &BlockLine) -> Option<String> {
    match &line.selectable {
        Selectable::None => None,
        Selectable::All => Some(line_string(&line.content)),
        Selectable::Spans(range) => {
            let text: String = line
                .content
                .spans
                .iter()
                .enumerate()
                .filter(|(index, _)| range.contains(index))
                .map(|(_, span)| span.content.as_ref())
                .collect();
            Some(text)
        }
    }
}

fn line_string(line: &Line<'_>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
}

pub(super) fn accent_style(animated: bool) -> Style {
    let palette = theme::current();
    let fg = if animated && !palette.is_bandless() {
        theme::blend(palette.bg_base, palette.accent_user, 0.65)
    } else {
        palette.accent_user
    };
    let style = Style::default().fg(fg);
    if palette.is_bandless() {
        style.add_modifier(ratatui::style::Modifier::BOLD)
    } else {
        style
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Color;
    use ratatui::text::Span;

    fn user_block() -> BlockOutput {
        BlockOutput {
            lines: vec![BlockLine {
                content: Line::from(vec![
                    Span::raw("┃"),
                    Span::raw("hello"),
                    Span::raw(" 10:12"),
                    Span::raw(" ◆"),
                    Span::raw(" ›"),
                ]),
                background: None,
                bg_start_col: 0,
                selectable: Selectable::Spans(1..2),
            }],
            accent: Some(super::super::types::AccentStyle { animated: false }),
            background: BlockBackground::Elevated,
            vpad_top: true,
            vpad_bottom: true,
            foldable: false,
            enlargeable: true,
        }
    }

    #[test]
    fn block_renderer_fills_unified_surface_and_excludes_chrome_from_copy() {
        crate::tui::theme::set_mode(crate::tui::theme::ThemeMode::Dark);
        let mut buffer = Buffer::empty(Rect::new(0, 0, 40, 3));
        let block = user_block();
        paint_block(&mut buffer, Rect::new(1, 0, 38, 3), &block, 2);
        let layout = HorizontalLayout::new(Rect::new(1, 0, 38, 3), 2);
        let accent = buffer.cell((layout.accent.x, 0)).unwrap().bg;
        let body = buffer.cell((layout.content.x, 0)).unwrap().bg;
        let stamp_x = layout.content.x.saturating_add(6);
        let stamp = buffer.cell((stamp_x, 0)).unwrap().bg;
        assert_eq!(accent, body);
        assert_eq!(body, stamp);
        assert_ne!(accent, Color::Reset);
        let copied = plain_text(&block.lines);
        assert_eq!(copied, "hello");
        assert_eq!(copy_lines("hello"), "hello");
        assert!(!copied.contains('┃'));
        assert!(!copied.contains('◆'));
        assert!(!copied.contains('›'));
        assert!(!copied.contains("10:12"));
    }
}
