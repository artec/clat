use ratatui::layout::{Constraint, Layout, Rect};

#[derive(Clone, Copy, Debug)]
pub(in crate::tui) struct HorizontalLayout {
    pub accent: Rect,
    pub left_padding: Rect,
    pub content: Rect,
    pub right_padding: Rect,
}

impl HorizontalLayout {
    pub(super) const ACCENT: u16 = 1;

    pub(in crate::tui) fn new(area: Rect, pad: u16) -> Self {
        let pad = pad.max(1);
        let [accent, left_padding, content, right_padding] = Layout::horizontal([
            Constraint::Length(Self::ACCENT),
            Constraint::Length(pad),
            Constraint::Min(1),
            Constraint::Length(pad),
        ])
        .areas(area);
        Self {
            accent,
            left_padding,
            content,
            right_padding,
        }
    }

    pub(super) fn content_width(self) -> u16 {
        self.content.width
    }

    /// 选框画进正文两侧的留白，不改变正文折行宽度。
    pub(in crate::tui) fn selection_area(self) -> Rect {
        Rect {
            x: self.accent.x.saturating_sub(1),
            y: self.accent.y,
            width: self.entry_width().saturating_add(2),
            height: self.accent.height,
        }
    }

    pub(super) fn entry_width(self) -> u16 {
        self.content_width()
            .saturating_add(self.accent.width)
            .saturating_add(self.left_padding.width)
            .saturating_add(self.right_padding.width)
    }
}
