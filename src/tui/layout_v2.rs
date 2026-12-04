//! 纯屏幕布局。只算矩形，不画、不写盘。
use std::cell::Cell;

use ratatui::layout::Rect;

thread_local! {
    static FRAME_ROWS: Cell<u16> = const { Cell::new(0) };
}

pub(super) fn note_frame_rows(rows: u16) {
    FRAME_ROWS.set(rows);
}

pub(super) fn frame_rows() -> u16 {
    FRAME_ROWS.get()
}

pub(super) const AUTO_COMPACT_MAX_ROWS: u16 = 20;
pub(super) const SHORT_TERMINAL_ROWS: u16 = 16;
pub(super) const SCROLLBACK_MIN_ROWS: u16 = 5;

/// `terminal_rows == 0` 表示尚未测量，不强制紧凑。结果从不回写偏好。
pub(super) fn effective_compact(user_compact: bool, terminal_rows: u16) -> bool {
    user_compact || (terminal_rows > 0 && terminal_rows <= AUTO_COMPACT_MAX_ROWS)
}

#[derive(Clone, Copy, Debug)]
pub(super) struct ScreenParams {
    pub area: Rect,
    pub user_compact: bool,
    pub composer_rows: u16,
    pub turn: bool,
    pub suggestions: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ScreenLayout {
    pub top: Rect,
    pub scrollback: Rect,
    pub turn: Rect,
    pub composer: Rect,
    pub shortcuts: Rect,
    pub gap: Rect,
    pub outer_hpad: u16,
    pub compact: bool,
    pub admitted_suggestions: u16,
}

impl ScreenLayout {
    pub(super) fn compute(params: ScreenParams) -> Self {
        let compact = effective_compact(params.user_compact, params.area.height);
        let short = params.area.height > 0 && params.area.height <= SHORT_TERMINAL_ROWS;
        let hpad = if compact { 1 } else { 2 };
        let rows = row_budget(params, compact, short);
        let placed = place_rows(params.area, hpad, &rows);
        Self {
            top: placed.top,
            scrollback: placed.scrollback,
            turn: placed.turn,
            composer: placed.composer,
            shortcuts: placed.shortcuts,
            gap: placed.gap,
            outer_hpad: hpad,
            compact,
            admitted_suggestions: rows.admitted,
        }
    }
}

struct RowBudget {
    header: u16,
    scroll: u16,
    turn: u16,
    composer: u16,
    shortcuts: u16,
    gap: u16,
    admitted: u16,
}

fn row_budget(params: ScreenParams, compact: bool, short: bool) -> RowBudget {
    let header = if compact || short { 1 } else { 2 };
    let shortcuts = 1;
    let gap = u16::from(!compact && !short && !params.turn);
    let mut turn = u16::from(params.turn && !short);
    let mut composer = if params.composer_rows == 0 {
        1
    } else {
        params.composer_rows
    };
    if short {
        turn = u16::from(params.turn);
    }
    let admitted = if short { 0 } else { params.suggestions };
    composer = composer.max(admitted);
    let mut scroll = params
        .area
        .height
        .saturating_sub(header + gap + turn + composer + shortcuts);
    if scroll < SCROLLBACK_MIN_ROWS {
        let need = SCROLLBACK_MIN_ROWS - scroll;
        let give = composer.saturating_sub(1).min(need);
        composer -= give;
        scroll += give;
    }
    scroll = scroll.min(
        params
            .area
            .height
            .saturating_sub(header + gap + shortcuts + composer + turn),
    );
    if params.area.height >= header + gap + SCROLLBACK_MIN_ROWS + shortcuts + composer + turn {
        scroll = scroll.max(SCROLLBACK_MIN_ROWS);
    }
    RowBudget {
        header,
        scroll,
        turn,
        composer,
        shortcuts,
        gap,
        admitted,
    }
}

struct Placed {
    top: Rect,
    scrollback: Rect,
    turn: Rect,
    composer: Rect,
    shortcuts: Rect,
    gap: Rect,
}

fn place_rows(area: Rect, hpad: u16, rows: &RowBudget) -> Placed {
    let inner_x = area.x.saturating_add(hpad.min(area.width / 2));
    let inner_w = area.width.saturating_sub(hpad.saturating_mul(2));
    let mut y = area.y;
    let top = row(inner_x, y, inner_w, rows.header.min(area.height));
    y = y.saturating_add(top.height);
    let scrollback = row(inner_x, y, inner_w, rows.scroll);
    y = y.saturating_add(scrollback.height);
    let gap = row(inner_x, y, inner_w, rows.gap);
    y = y.saturating_add(gap.height);
    let turn = row(inner_x, y, inner_w, rows.turn);
    y = y.saturating_add(turn.height);
    let composer = row(inner_x, y, inner_w, rows.composer);
    y = y.saturating_add(composer.height);
    let shortcuts = row(inner_x, y, inner_w, rows.shortcuts);
    Placed {
        top,
        scrollback,
        turn,
        composer,
        shortcuts,
        gap,
    }
}

fn row(x: u16, y: u16, width: u16, height: u16) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_v2_enforces_auto_compact_and_never_starves_scrollback() {
        assert!(effective_compact(false, 20));
        assert!(!effective_compact(false, 21));
        assert!(effective_compact(true, 80));
        assert!(!effective_compact(false, 0));
        for (width, height) in [(40, 12), (80, 24), (140, 40)] {
            let layout = ScreenLayout::compute(ScreenParams {
                area: Rect::new(0, 0, width, height),
                user_compact: false,
                composer_rows: 3,
                turn: false,
                suggestions: 2,
            });
            assert!(
                layout.scrollback.height >= SCROLLBACK_MIN_ROWS,
                "{width}x{height} starved scrollback: {}",
                layout.scrollback.height
            );
            assert!(layout.scrollback.bottom() <= height);
            assert!(layout.composer.bottom() <= height);
            assert!(layout.shortcuts.bottom() <= height);
            assert!(layout.scrollback.right() <= width);
            assert!(layout.top.height >= 1);
        }
        let tight = ScreenLayout::compute(ScreenParams {
            area: Rect::new(0, 0, 40, 12),
            user_compact: false,
            composer_rows: 3,
            turn: false,
            suggestions: 2,
        });
        assert!(tight.compact);
        assert_eq!(tight.outer_hpad, 1);
        let wide = ScreenLayout::compute(ScreenParams {
            area: Rect::new(0, 0, 140, 40),
            user_compact: false,
            composer_rows: 3,
            turn: false,
            suggestions: 2,
        });
        assert!(!wide.compact);
        assert_eq!(wide.outer_hpad, 2);
        let short_suggest = ScreenLayout::compute(ScreenParams {
            area: Rect::new(0, 0, 80, 16),
            user_compact: false,
            composer_rows: 3,
            turn: false,
            suggestions: 3,
        });
        assert_eq!(short_suggest.admitted_suggestions, 0);
        let tall_suggest = ScreenLayout::compute(ScreenParams {
            area: Rect::new(0, 0, 80, 40),
            user_compact: false,
            composer_rows: 3,
            turn: false,
            suggestions: 3,
        });
        assert_eq!(tall_suggest.admitted_suggestions, 3);
        assert!(tall_suggest.scrollback.height >= SCROLLBACK_MIN_ROWS);
    }
}
