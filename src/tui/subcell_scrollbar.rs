//! 1/8 格滚动条。满格用同色前景和背景铺满，避免块字符之间露出条纹。
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::tui::theme;

const SUBCELL: u32 = 8;
const EIGHTHS: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

pub(super) fn thumb_subs(
    content: u32,
    viewport: u32,
    offset: u32,
    track_rows: u32,
) -> Option<(u32, u32)> {
    if track_rows == 0 || content <= viewport {
        return None;
    }
    let track = track_rows * SUBCELL;
    let thumb = ((u64::from(viewport) * u64::from(track)) / u64::from(content)).max(1) as u32;
    let thumb = thumb.min(track);
    let max_offset = content - viewport;
    let travel = track - thumb;
    let start = if max_offset == 0 {
        0
    } else {
        (u64::from(offset.min(max_offset)) * u64::from(travel) / u64::from(max_offset)) as u32
    };
    Some((start, start + thumb))
}

pub(super) fn thumb_rows(
    content: usize,
    viewport: usize,
    offset: usize,
    track_rows: u16,
) -> Option<std::ops::Range<u16>> {
    if track_rows == 0 || content <= viewport {
        return None;
    }
    let max_offset = content - viewport;
    let length = ((viewport as u64 * u64::from(track_rows) / content as u64) as u16).max(1);
    let travel = track_rows - length;
    let start = (offset.min(max_offset) as u64 * u64::from(travel) / max_offset as u64) as u16;
    Some(start..start + length)
}

pub(super) fn paint_transcript(
    buffer: &mut Buffer,
    area: Rect,
    content: usize,
    viewport: usize,
    offset: usize,
    following: bool,
) {
    let Some(rows) = thumb_rows(content, viewport, offset, area.height) else {
        return;
    };
    let color = if following {
        theme::style(theme::Role::ScrollThumb)
    } else {
        Style::default().fg(theme::current().gray)
    };
    // 终端可能把最右格的背景延伸到窗口留白。滑块只用等宽前景线条。
    let glyph = super::glyphs::choose("┃", "|");
    for row in rows {
        if let Some(cell) = buffer.cell_mut((area.x, area.y + row)) {
            cell.set_symbol(glyph).set_style(color);
        }
    }
}

pub(super) fn offset_for_track_row(
    row: u16,
    track_rows: u16,
    content: usize,
    viewport: usize,
) -> usize {
    if track_rows == 0 || content <= viewport {
        return 0;
    }
    let max_offset = content - viewport;
    let last = usize::from(track_rows.saturating_sub(1)).max(1);
    usize::from(row.min(track_rows.saturating_sub(1))) * max_offset / last
}

/// 轨道左侧额外 1 列作为宽容抓取区，细窄的 1 列滚动条更容易点中。
pub(super) fn hit(area: Rect, x: u16, y: u16, content: usize, viewport: usize) -> bool {
    let grab = Rect {
        x: area.x.saturating_sub(1),
        width: area.width + (area.x - area.x.saturating_sub(1)),
        ..area
    };
    content > viewport && grab.contains((x, y).into())
}

pub(super) fn offset_from_row(area: Rect, row: u16, content: usize, viewport: usize) -> usize {
    let local = row.saturating_sub(area.y);
    offset_for_track_row(local, area.height, content, viewport)
}

pub(super) fn paint(
    buffer: &mut Buffer,
    area: Rect,
    content: usize,
    viewport: usize,
    offset: usize,
    following: bool,
) {
    let Some((start, end)) = thumb_subs(
        content as u32,
        viewport as u32,
        offset as u32,
        u32::from(area.height),
    ) else {
        return;
    };
    let palette = theme::current();
    let (thumb, track) = if following {
        (
            theme::style(theme::Role::ScrollThumb)
                .fg
                .unwrap_or(palette.gray_dim),
            theme::style(theme::Role::ScrollTrack)
                .fg
                .unwrap_or(palette.bg_base),
        )
    } else {
        (palette.gray, palette.bg_highlight)
    };
    let colors = BarColors {
        thumb,
        track,
        bandless: palette.is_bandless(),
    };
    let x = area.right().saturating_sub(1);
    for row in 0..area.height {
        paint_row(buffer, (x, area.y + row), row, (start, end), &colors);
    }
}

struct BarColors {
    thumb: ratatui::style::Color,
    track: ratatui::style::Color,
    bandless: bool,
}

fn paint_row(buffer: &mut Buffer, at: (u16, u16), row: u16, span: (u32, u32), colors: &BarColors) {
    let row_start = u32::from(row) * SUBCELL;
    let overlap_start = span.0.max(row_start);
    let overlap_end = span.1.min(row_start + SUBCELL);
    if overlap_end <= overlap_start {
        return;
    }
    let from = overlap_start - row_start;
    let covered = overlap_end - overlap_start;
    let (glyph, fg, bg) = if from != 0 || covered == SUBCELL {
        (EIGHTHS[covered as usize], colors.thumb, colors.track)
    } else {
        (
            EIGHTHS[(SUBCELL - covered) as usize],
            colors.track,
            colors.thumb,
        )
    };
    let Some(cell) = buffer.cell_mut(at) else {
        return;
    };
    cell.set_symbol(&glyph.to_string());
    if colors.bandless {
        cell.set_style(theme::current().dim());
    } else if covered == SUBCELL {
        cell.set_style(Style::default().fg(colors.thumb).bg(colors.thumb));
    } else {
        cell.set_style(Style::default().fg(fg).bg(bg));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subcell_scrollbar_maps_click_and_drag_accurately_to_scroll_offset() {
        let content = 80usize;
        let viewport = 10usize;
        let track = 10u16;
        assert_eq!(offset_for_track_row(0, track, content, viewport), 0);
        assert_eq!(
            offset_for_track_row(track - 1, track, content, viewport),
            70
        );
        let middle = offset_for_track_row(5, track, content, viewport);
        assert!((30..=40).contains(&middle), "{middle}");
        let dragged = offset_for_track_row(2, track, content, viewport);
        assert!(dragged > 0 && dragged < middle);
        let thumb = thumb_subs(content as u32, viewport as u32, 0, u32::from(track)).unwrap();
        assert!(thumb.0 < thumb.1);
        assert!(thumb.1 <= u32::from(track) * SUBCELL);
        assert!(thumb_subs(4, 10, 0, 10).is_none());
        let area = Rect::new(19, 4, 1, track);
        assert!(hit(area, 19, 4, content, viewport));
        assert!(hit(area, 18, 4, content, viewport));
        assert!(!hit(area, 17, 4, content, viewport));
        assert!(!hit(area, 19, 4, 4, 10));
        assert_eq!(offset_from_row(area, 4, content, viewport), 0);
        assert_eq!(offset_from_row(area, 13, content, viewport), 70);
    }
}
