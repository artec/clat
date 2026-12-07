//! Frontend message identity, never a persistent journal index.
use super::*;

#[derive(Clone)]
pub(crate) struct BodyMatch {
    pub identity: u64,
    pub offset: usize,
    pub row: usize,
    pub preview: String,
}

impl ConversationModel {
    pub(crate) fn find_body(
        &mut self,
        query: &str,
        width: usize,
        visibility: ToolCardVisibility,
    ) -> Vec<BodyMatch> {
        self.ensure_rendered(width);
        let query = query.to_lowercase();
        if !query.is_empty() {
            self.render_matching_hidden_items(&query, width);
        }
        let slots = grouping::build_display_slots(&self.items, visibility, &self.expanded_groups);
        let mut matches = Vec::new();
        let mut row = 0;
        for slot in &slots {
            let rows = grouping::slot_rows(
                slot,
                &self.items,
                visibility,
                &self.expanded_cards,
                self.locale,
            );
            if let grouping::DisplaySlot::Item { index } = slot {
                let (item, cache) = &self.items[*index];
                let text = match item {
                    ConversationItem::User { text } | ConversationItem::Assistant { text, .. } => {
                        Some(text)
                    }
                    _ => None,
                };
                if let Some(text) = text.filter(|_| !query.is_empty()) {
                    let search_lines = if cache.round_hidden {
                        cache.rendered.lines.as_slice()
                    } else {
                        rows.as_slice()
                    };
                    let (folded, source_offsets) = folded_source(text);
                    let body_start = match item {
                        ConversationItem::Assistant { .. } => {
                            let body_width = width.saturating_sub(2).max(1);
                            let body_rows = if cache.rendered.marker.is_some() {
                                render_markdown_streaming(text, body_width).len()
                            } else {
                                render_markdown_with_tables(text, body_width, self.locale)
                                    .0
                                    .len()
                            };
                            search_lines.len().saturating_sub(body_rows)
                        }
                        _ => 0,
                    };
                    for (occurrence, (folded_offset, _)) in folded.match_indices(&query).enumerate()
                    {
                        if matches.len() >= 2000 {
                            break;
                        }
                        let offset = source_offsets[folded_offset];
                        let line = cache.rendered.folded_user_row.unwrap_or_else(|| {
                            occurrence_row(&search_lines[body_start..], &query, occurrence)
                        });
                        matches.push(BodyMatch {
                            identity: cache.identity,
                            offset,
                            row: row + body_start + line,
                            preview: text[offset..].chars().take(120).collect(),
                        });
                    }
                }
            }
            row += rows.as_slice().len() + usize::from(!rows.as_slice().is_empty());
        }
        matches
    }

    /// 仅对确实包含搜索词的折叠隐藏项按需补渲染，保持常规滚动与历史加载零开销。
    fn render_matching_hidden_items(&mut self, query: &str, width: usize) {
        let hits: Vec<usize> =
            self.items
                .iter()
                .enumerate()
                .filter_map(|(index, (item, cache))| {
                    if !cache.round_hidden {
                        return None;
                    }
                    let text = match item {
                        ConversationItem::User { text }
                        | ConversationItem::Assistant { text, .. } => text,
                        _ => return None,
                    };
                    text.to_lowercase().contains(query).then_some(index)
                })
                .collect();
        for index in hits {
            self.refresh_hidden_item_for_find(index, width);
        }
    }
}

fn folded_source(text: &str) -> (String, Vec<usize>) {
    let mut folded = String::new();
    let mut offsets = Vec::new();
    for (offset, character) in text.char_indices() {
        for lower in character.to_lowercase() {
            folded.push(lower);
            offsets.extend(std::iter::repeat_n(offset, lower.len_utf8()));
        }
    }
    (folded, offsets)
}

fn occurrence_row(lines: &[Line<'static>], query: &str, mut occurrence: usize) -> usize {
    for (row, line) in lines.iter().enumerate() {
        let count = line.to_string().to_lowercase().matches(query).count();
        if occurrence < count {
            return row;
        }
        occurrence -= count;
    }
    // Raw Markdown syntax or a match crossing a wrap boundary: anchor the body
    // and show the exact source occurrence in the find panel, never a Think row.
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn body_search_excludes_thinking_and_keeps_identity_after_prefix_insert() {
        let mut model = ConversationModel::new();
        model.push_user("用户 needle needle".into());
        model.push_item(ConversationItem::Assistant {
            text: "first needle\n\nsecond needle after İ".into(),
            reasoning: Some("needle in private thinking".into()),
            reasoning_running: false,
            tool_calls: Vec::new(),
            provider: String::new(),
            model: String::new(),
        });
        model.open_tool_card("test".into(), "needle tool".into(), Value::Null);
        let hits = model.find_body("needle", 40, ToolCardVisibility::Collapsed);
        assert_eq!(hits.len(), 4);
        assert!(hits[3].row > hits[2].row);
        assert_eq!(hits[3].preview, "needle after İ");
        let id = hits[0].identity;
        let mut prefix = ConversationModel::new();
        prefix.push_user("earlier needle".into());
        prefix.items.append(&mut model.items);
        model.items = prefix.items;
        let hits = model.find_body("needle", 15, ToolCardVisibility::Hidden);
        assert_eq!(hits.len(), 5);
        assert_eq!(hits[1].identity, id);
        assert_eq!(hits[2].identity, id);
        assert_ne!(hits[1].offset, hits[2].offset);
    }
}
