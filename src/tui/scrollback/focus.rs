//! 可见块的行区间与裁剪矩形。绘制、命中和滚动共用这一份几何。
use ratatui::layout::Rect;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::tui) struct BlockSpan {
    pub index: usize,
    pub key: u64,
    pub count: usize,
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::tui) struct ClippedBlock {
    pub rect: Rect,
    pub crop_top: bool,
    pub crop_bottom: bool,
}

pub(in crate::tui) fn clip_block(
    span: &BlockSpan,
    content: Rect,
    view_start: usize,
) -> Option<ClippedBlock> {
    if content.height == 0 || span.end <= span.start {
        return None;
    }
    let view_end = view_start + usize::from(content.height);
    let top = span.start.max(view_start);
    let bottom = span.end.min(view_end);
    if bottom <= top {
        return None;
    }
    Some(ClippedBlock {
        rect: Rect {
            x: content.x,
            y: content.y + (top - view_start) as u16,
            width: content.width,
            height: (bottom - top) as u16,
        },
        crop_top: span.start < view_start,
        crop_bottom: span.end > view_end,
    })
}

pub(in crate::tui) fn reveal_start(
    span_start: usize,
    span_end: usize,
    view_start: usize,
    visible: usize,
) -> usize {
    let visible = visible.max(1);
    if span_start < view_start {
        span_start
    } else if span_end > view_start + visible {
        span_end.saturating_sub(visible)
    } else {
        view_start
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipped_blocks_follow_height_and_hide_the_cropped_edge() {
        let content = Rect::new(2, 4, 40, 10);
        let spans = [
            BlockSpan {
                index: 0,
                key: 0,
                count: 1,
                start: 0,
                end: 2,
            },
            BlockSpan {
                index: 2,
                key: 2,
                count: 1,
                start: 3,
                end: 8,
            },
            BlockSpan {
                index: 4,
                key: 4,
                count: 1,
                start: 9,
                end: 15,
            },
        ];
        let clipped: Vec<_> = spans
            .iter()
            .filter_map(|span| clip_block(span, content, 0))
            .collect();
        let heights: Vec<_> = clipped.iter().map(|block| block.rect.height).collect();
        assert_eq!(heights, vec![2, 5, 1]);
        assert_ne!(clipped[0].rect.y, clipped[1].rect.y);
        assert!(clipped[2].crop_bottom);
        assert!(!clipped[0].crop_top);
        let above = BlockSpan {
            index: 0,
            key: 0,
            count: 1,
            start: 0,
            end: 6,
        };
        let partial = clip_block(&above, content, 4).unwrap();
        assert!(partial.crop_top);
        assert!(!partial.crop_bottom);
        assert_eq!(partial.rect.y, content.y);
        assert_eq!(partial.rect.height, 2);
        assert_eq!(reveal_start(0, 4, 10, 5), 0);
        assert_eq!(reveal_start(20, 30, 0, 5), 25);
        assert_eq!(reveal_start(2, 4, 0, 10), 0);
    }
}
