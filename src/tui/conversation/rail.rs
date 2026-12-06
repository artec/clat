//! Decorations live outside selectable transcript columns.
use super::*;
use crate::tui::glyphs;
use ratatui::style::Style;
impl ConversationModel {
    pub(crate) fn accent_rails(
        &self,
        start: usize,
        count: usize,
        visibility: ToolCardVisibility,
        tick: u64,
    ) -> Vec<(usize, Span<'static>)> {
        let layout = self.transcript_layout(visibility);
        let mut result = Vec::new();
        let limit = start.saturating_add(count);
        for block in layout.window(start, limit) {
            let row = block.span.start;
            let begin = start.saturating_sub(row);
            let end = limit.min(block.span.end) - row;
            for offset in begin..end {
                if let Some(span) = self.rail_cell(&block.slot, offset, tick) {
                    result.push((row + offset - start, span))
                }
            }
        }
        result
    }
    fn rail_cell(
        &self,
        slot: &grouping::DisplaySlot,
        offset: usize,
        tick: u64,
    ) -> Option<Span<'static>> {
        let p = theme::current();
        let grouping::DisplaySlot::Item { index } = slot else {
            return Some(Span::styled(
                format!("{} ", glyphs::accent_bar()),
                theme::style(theme::Role::Dim),
            ));
        };
        let (item, cache) = &self.items[*index];
        let (color, animated) = match item {
            ConversationItem::User { .. } => {
                if self.user_is_steering(*index) {
                    return None;
                }
                return Some(Span::styled(
                    format!("{} ", glyphs::accent_bar()),
                    Style::default().bg(p.bg_light).fg(p.accent_user),
                ));
            }
            ConversationItem::ToolCard { state, .. } => match state {
                CardState::Pending => (p.accent_running, true),
                CardState::Settled {
                    is_error: false, ..
                } => (p.accent_model, false),
                _ => (p.accent_error, false),
            },
            ConversationItem::Assistant {
                reasoning: Some(text),
                reasoning_running,
                ..
            } if !text.trim().is_empty() && !cache.round_hide_reasoning => {
                let line = cache.rendered.lines.get(offset)?;
                if offset != 0
                    && !line.spans.first().is_some_and(|s| {
                        s.content.is_empty() && s.style == theme::style(theme::Role::ThinkingGlyph)
                    })
                {
                    return None;
                }
                (p.accent_thinking, *reasoning_running)
            }
            _ => return None,
        };
        let wave =
            0.6 + 0.4 * ((tick as f64 * 0.15 + offset as f64 / 16.0) * std::f64::consts::TAU).cos();
        let style = if !animated {
            Style::default().fg(color)
        } else if p.is_bandless() {
            Style::default().fg(color).add_modifier(if wave >= 0.6 {
                Modifier::BOLD
            } else {
                Modifier::DIM
            })
        } else {
            Style::default().fg(theme::blend(p.bg_base, color, wave))
        };
        Some(Span::styled(format!("{} ", glyphs::accent_bar()), style))
    }
}
