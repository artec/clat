use std::ops::Range;

use ratatui::style::Color;
use ratatui::text::Line;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::tui) struct AccentStyle {
    pub animated: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(in crate::tui) enum BlockBackground {
    #[default]
    None,
    Elevated,
    Sunken,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(in crate::tui) enum Selectable {
    #[default]
    All,
    Spans(Range<usize>),
    None,
}

#[derive(Clone, Debug)]
pub(in crate::tui) struct BlockLine {
    pub content: Line<'static>,
    pub background: Option<Color>,
    pub bg_start_col: u16,
    pub selectable: Selectable,
}

impl Selectable {
    pub(in crate::tui) fn range(&self, len: usize) -> Option<Range<usize>> {
        match self {
            Self::All => Some(0..len),
            Self::Spans(r) => Some(r.clone()),
            Self::None => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(in crate::tui) struct BlockOutput {
    pub lines: Vec<BlockLine>,
    pub accent: Option<AccentStyle>,
    pub background: BlockBackground,
    pub vpad_top: bool,
    pub vpad_bottom: bool,
    pub foldable: bool,
    pub enlargeable: bool,
}
