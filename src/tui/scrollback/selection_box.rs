//! 选中块右上角的复制与放大按钮。按钮画在选区扩展列上，不改变正文折行宽度。
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::Span;

use crate::tui::theme;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::tui) struct SelectionChrome {
    pub copy: Rect,
    pub enlarge: Option<Rect>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::tui) enum ChromeHit {
    Copy,
    Enlarge,
}

pub(super) fn chrome_for(area: Rect, enlargeable: bool) -> SelectionChrome {
    // 最右列保留给外侧右括号，复制与放大按钮紧贴其内侧排布，避免覆写右上角 ╮。
    let inner_right = area.right().saturating_sub(1);
    let enlarge = enlargeable.then(|| button(inner_right.saturating_sub(3), area.y));
    let copy_x = match enlarge {
        Some(rect) => rect.x.saturating_sub(4),
        None => inner_right.saturating_sub(3),
    };
    SelectionChrome {
        copy: button(copy_x, area.y),
        enlarge,
    }
}

fn button(x: u16, y: u16) -> Rect {
    Rect {
        x,
        y,
        width: 3,
        height: 1,
    }
}

pub(in crate::tui) fn hit(chrome: SelectionChrome, x: u16, y: u16) -> Option<ChromeHit> {
    if contains(chrome.copy, x, y) {
        return Some(ChromeHit::Copy);
    }
    chrome
        .enlarge
        .filter(|rect| contains(*rect, x, y))
        .map(|_| ChromeHit::Enlarge)
}

fn contains(rect: Rect, x: u16, y: u16) -> bool {
    x >= rect.x && x < rect.right() && y >= rect.y && y < rect.bottom()
}

pub(in crate::tui) fn paint(
    buffer: &mut Buffer,
    area: Rect,
    enlargeable: bool,
    crop_top: bool,
    crop_bottom: bool,
    pointer: Option<(u16, u16)>,
) -> SelectionChrome {
    let chrome = chrome_for(area, enlargeable && !crop_top);
    paint_outline(buffer, area, crop_top, crop_bottom);
    if !crop_top {
        let hovered = |rect: Rect| pointer.is_some_and(|(x, y)| contains(rect, x, y));
        let fits_inside = |rect: Rect| rect.x > area.x && rect.right() < area.right();
        if fits_inside(chrome.copy) {
            paint_label(
                buffer,
                chrome.copy,
                super::super::glyphs::copy_icon(),
                hovered(chrome.copy),
            );
        }
        if let Some(rect) = chrome.enlarge.filter(|rect| fits_inside(*rect)) {
            paint_label(
                buffer,
                rect,
                super::super::glyphs::enlarge_icon(),
                hovered(rect),
            );
        }
    }
    chrome
}

fn paint_outline(buffer: &mut Buffer, area: Rect, crop_top: bool, crop_bottom: bool) {
    if area.width < 2 || area.height == 0 {
        return;
    }
    let left = area.x;
    let right = area.right().saturating_sub(1);
    if right <= left {
        return;
    }
    let style = theme::style(theme::Role::Dim);
    // 单行未裁剪块（如收缩摘要或单行卡片）直接画对称圆括号 ( ... )，
    // 避免上下角在同一行互相覆写成残缺的 ╰ / ╯。
    if area.height == 1 {
        let (left_glyph, right_glyph) = match (crop_top, crop_bottom) {
            (false, false) => ("(", ")"),
            (true, false) => (
                super::super::glyphs::choose("╰", "+"),
                super::super::glyphs::choose("╯", "+"),
            ),
            (false, true) => (
                super::super::glyphs::choose("╭", "+"),
                super::super::glyphs::choose("╮", "+"),
            ),
            (true, true) => (
                super::super::glyphs::choose("┆", ":"),
                super::super::glyphs::choose("┆", ":"),
            ),
        };
        paint_corner(buffer, left, area.y, left_glyph, style);
        paint_corner(buffer, right, area.y, right_glyph, style);
        return;
    }
    let bar = super::super::glyphs::choose("│", "|");
    let dash = super::super::glyphs::choose("┆", ":");
    for y in area.y..area.bottom() {
        let first = y == area.y;
        let last = y + 1 == area.bottom();
        let (left_glyph, right_glyph) = if first && !crop_top {
            (
                super::super::glyphs::choose("╭", "+"),
                super::super::glyphs::choose("╮", "+"),
            )
        } else if last && !crop_bottom {
            (
                super::super::glyphs::choose("╰", "+"),
                super::super::glyphs::choose("╯", "+"),
            )
        } else if (first && crop_top) || (last && crop_bottom) {
            (dash, dash)
        } else {
            (bar, bar)
        };
        paint_corner(buffer, left, y, left_glyph, style);
        paint_corner(buffer, right, y, right_glyph, style);
    }
}

fn paint_corner(buffer: &mut Buffer, x: u16, y: u16, glyph: &str, style: ratatui::style::Style) {
    buffer.set_span(x, y, &Span::styled(glyph, style), 1);
}

fn paint_label(buffer: &mut Buffer, rect: Rect, label: &str, hovered: bool) {
    let style = if hovered {
        ratatui::style::Style::default().fg(theme::current().text_primary)
    } else {
        theme::style(theme::Role::Dim)
    };
    buffer.set_span(rect.x, rect.y, &Span::styled(label, style), rect.width);
}

#[cfg(test)]
mod tests {
    use super::super::layout::HorizontalLayout;
    use super::*;
    use crate::tui::block_viewer::Viewer;

    #[test]
    fn selection_box_renders_buttons_and_enlarge_opens_block_viewer() {
        let area = Rect::new(2, 1, 40, 6);
        let before = HorizontalLayout::new(area, 2).content_width();
        let chrome = chrome_for(HorizontalLayout::new(area, 2).selection_area(), true);
        assert_eq!(HorizontalLayout::new(area, 2).content_width(), before);
        assert!(hit(chrome, chrome.copy.x, chrome.copy.y) == Some(ChromeHit::Copy));
        let enlarge = chrome.enlarge.unwrap();
        assert_eq!(hit(chrome, enlarge.x, enlarge.y), Some(ChromeHit::Enlarge));
        let copied = "hello";
        let mut viewer = Viewer::open(copied, 9);
        assert_eq!(
            viewer.on_key(crossterm::event::KeyCode::Esc),
            crate::tui::block_viewer::ViewerEvent::Closed(9)
        );
        let edge = HorizontalLayout::new(Rect::new(0, 0, 20, 4), 2).selection_area();
        assert_eq!(edge.x, 0);
        let mut buffer = Buffer::empty(Rect::new(0, 0, 50, 8));
        let painted = paint(
            &mut buffer,
            HorizontalLayout::new(area, 2).selection_area(),
            true,
            false,
            false,
            None,
        );
        let glyph = |buffer: &Buffer, rect: Rect| {
            (0..rect.width)
                .map(|dx| buffer.cell((rect.x + dx, rect.y)).unwrap().symbol())
                .collect::<String>()
        };
        assert_eq!(
            glyph(&buffer, painted.copy),
            crate::tui::glyphs::copy_icon()
        );
        let copy = buffer
            .cell((painted.copy.x + 1, painted.copy.y))
            .expect("copy");
        assert_eq!(copy.fg, theme::style(theme::Role::Dim).fg.unwrap());
        let enlarge_rect = painted.enlarge.unwrap();
        assert_eq!(
            glyph(&buffer, enlarge_rect),
            crate::tui::glyphs::enlarge_icon()
        );
        let mut hovered = Buffer::empty(Rect::new(0, 0, 50, 8));
        paint(
            &mut hovered,
            HorizontalLayout::new(area, 2).selection_area(),
            true,
            false,
            false,
            Some((painted.copy.x + 1, painted.copy.y)),
        );
        let hot = hovered
            .cell((painted.copy.x + 1, painted.copy.y))
            .expect("hovered copy");
        assert_eq!(hot.fg, theme::current().text_primary);
        assert_eq!(
            glyph(&hovered, painted.copy),
            crate::tui::glyphs::copy_icon()
        );
        let mut cropped = Buffer::empty(Rect::new(0, 0, 30, 6));
        paint(
            &mut cropped,
            Rect::new(0, 1, 20, 3),
            true,
            true,
            false,
            None,
        );
        let edge = cropped.cell((0, 1)).unwrap().symbol();
        assert_eq!(edge, crate::tui::glyphs::choose("┆", ":"));
        assert_ne!(edge, crate::tui::glyphs::choose("╭", "+"));
    }

    #[test]
    fn selection_box_draws_outer_symmetric_brackets_for_single_and_multi_line_blocks() {
        // 多行块：左右括号必须严格落在选区最外侧（area.x 与 area.right() - 1），
        // 且首行右上角 ╮ 不得被放大按钮覆写。
        let multi_area = Rect::new(1, 2, 42, 4);
        let mut multi = Buffer::empty(Rect::new(0, 0, 50, 8));
        let chrome = paint(&mut multi, multi_area, true, false, false, None);
        let left = multi_area.x;
        let right = multi_area.right() - 1;
        assert_eq!(
            multi.cell((left, multi_area.y)).unwrap().symbol(),
            crate::tui::glyphs::choose("╭", "+")
        );
        assert_eq!(
            multi.cell((right, multi_area.y)).unwrap().symbol(),
            crate::tui::glyphs::choose("╮", "+")
        );
        assert_eq!(
            multi.cell((left, multi_area.y + 1)).unwrap().symbol(),
            crate::tui::glyphs::choose("│", "|")
        );
        assert_eq!(
            multi.cell((right, multi_area.y + 1)).unwrap().symbol(),
            crate::tui::glyphs::choose("│", "|")
        );
        assert_eq!(
            multi
                .cell((left, multi_area.bottom() - 1))
                .unwrap()
                .symbol(),
            crate::tui::glyphs::choose("╰", "+")
        );
        assert_eq!(
            multi
                .cell((right, multi_area.bottom() - 1))
                .unwrap()
                .symbol(),
            crate::tui::glyphs::choose("╯", "+")
        );
        let enlarge = chrome.enlarge.expect("enlarge button");
        assert!(
            enlarge.right() <= right,
            "enlarge button {:?} must stay inside right bracket column {right}",
            enlarge
        );

        // 单行块（如收缩后的轮次/工具摘要）：不得画成残缺的 ╰/╯，应画对称单行括号 ( ... )。
        let single_area = Rect::new(1, 3, 42, 1);
        let mut single = Buffer::empty(Rect::new(0, 0, 50, 6));
        paint(&mut single, single_area, true, false, false, None);
        assert_eq!(single.cell((left, single_area.y)).unwrap().symbol(), "(");
        assert_eq!(single.cell((right, single_area.y)).unwrap().symbol(), ")");
    }
}
