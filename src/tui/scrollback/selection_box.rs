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
    let enlarge = enlargeable.then(|| button(area.right().saturating_sub(3), area.y));
    let copy_x = enlarge
        .map(|rect| rect.x)
        .unwrap_or_else(|| area.right())
        .saturating_sub(4);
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
        paint_label(
            buffer,
            chrome.copy,
            super::super::glyphs::copy_icon(),
            hovered(chrome.copy),
        );
        if let Some(rect) = chrome.enlarge {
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
    let right = area.right().saturating_sub(2);
    if right <= left {
        return;
    }
    let style = theme::style(theme::Role::Dim);
    let vertical = if crop_top {
        super::super::glyphs::choose("┆", ":")
    } else {
        super::super::glyphs::choose("│", "|")
    };
    for y in area.y..area.bottom() {
        let last = y + 1 == area.bottom();
        let glyph = if last && crop_bottom {
            super::super::glyphs::choose("┆", ":")
        } else if y == area.y {
            vertical
        } else {
            super::super::glyphs::choose("│", "|")
        };
        paint_corner(buffer, left, y, glyph, style);
        paint_corner(buffer, right, y, glyph, style);
    }
    if !crop_top {
        paint_corner(
            buffer,
            left,
            area.y,
            super::super::glyphs::choose("╭", "+"),
            style,
        );
        paint_corner(
            buffer,
            right,
            area.y,
            super::super::glyphs::choose("╮", "+"),
            style,
        );
    }
    if !crop_bottom {
        let y = area.bottom().saturating_sub(1);
        paint_corner(
            buffer,
            left,
            y,
            super::super::glyphs::choose("╰", "+"),
            style,
        );
        paint_corner(
            buffer,
            right,
            y,
            super::super::glyphs::choose("╯", "+"),
            style,
        );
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
}
