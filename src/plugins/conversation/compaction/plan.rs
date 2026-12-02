//! Frozen, side-effect-free span used by every compaction path.
use super::*;
use std::collections::HashSet;
use std::ops::Range;

pub(crate) struct CompactionPlan<'a> {
    range: Range<usize>,
    tokens: u64,
    nodes: &'a [CompactionNode],
}
impl<'a> CompactionPlan<'a> {
    #[cfg(test)]
    pub fn new(nodes: &'a [CompactionNode], range: Range<usize>) -> Result<Self, String> {
        Self::build(nodes, range, None, false)
    }

    /// 结合目标模型配置估算源区间体积（含按端点规则会回传的 `reasoning_content`）。
    pub fn new_for_config(
        nodes: &'a [CompactionNode],
        range: Range<usize>,
        config: &ModelConfig,
        has_tools: bool,
    ) -> Result<Self, String> {
        Self::build(nodes, range, Some(config), has_tools)
    }

    fn build(
        nodes: &'a [CompactionNode],
        range: Range<usize>,
        config: Option<&ModelConfig>,
        has_tools: bool,
    ) -> Result<Self, String> {
        let selected = nodes
            .get(range.clone())
            .filter(|nodes| !nodes.is_empty())
            .ok_or("invalid compaction range")?;
        if range.start > 0 && nodes[range.start - 1].seq == selected[0].seq
            || nodes
                .get(range.end)
                .is_some_and(|node| node.seq == selected.last().unwrap().seq)
            || !balanced(selected)
        {
            return Err("compaction range splits a node or tool exchange".into());
        }
        let tokens = match config {
            Some(config) => {
                let items: Vec<_> = selected.iter().map(|node| node.item.clone()).collect();
                crate::model::estimate_items_tokens_for_config(config, &items, has_tools, None)
            }
            None => selected
                .iter()
                .map(|node| estimate_item(&node.item) as u64)
                .sum(),
        };
        Ok(Self {
            range,
            tokens,
            nodes,
        })
    }
    pub fn items(&self) -> Vec<ModelItem> {
        self.nodes[self.range.clone()]
            .iter()
            .map(|node| node.item.clone())
            .collect()
    }
    pub fn range(&self) -> Range<usize> {
        self.range.clone()
    }
    pub fn selected_tokens(&self) -> u64 {
        self.tokens
    }
    pub fn validate_summary(&self, summary: &str) -> Result<(), String> {
        self.candidate(summary).map(|_| ())
    }
    pub fn candidate(
        &self,
        summary: &str,
    ) -> Result<super::candidate::CompactionCandidate<'a>, String> {
        self.candidate_with_sources(summary, None, &|_| None)
    }

    pub(crate) fn candidate_with_sources(
        &self,
        summary: &str,
        session_id: Option<&str>,
        recover: &dyn Fn(u64) -> Option<(u64, crate::tool::ToolResult)>,
    ) -> Result<super::candidate::CompactionCandidate<'a>, String> {
        super::candidate::CompactionCandidate::new(
            self.nodes,
            self.range.clone(),
            self.tokens,
            summary,
            session_id,
            recover,
        )
    }
}

pub(super) fn balanced(nodes: &[CompactionNode]) -> bool {
    let mut pending = HashSet::new();
    for node in nodes {
        match &node.item {
            ModelItem::ToolCall(call) => {
                if !pending.insert(&call.id) {
                    return false;
                }
            }
            ModelItem::ToolResult(result) => {
                if !pending.remove(&result.call_id) {
                    return false;
                }
            }
            ModelItem::User { .. } if !pending.is_empty() => return false,
            _ => {}
        }
    }
    pending.is_empty()
}
