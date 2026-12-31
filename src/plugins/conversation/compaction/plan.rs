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
            || !compactable_range(nodes, range.clone())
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
        pair_dangling_calls(self.nodes, self.range.clone())
    }
    /// Compaction may insert a synthetic result but never an extra user.
    /// Bind the durable identity to each resulting message position.
    pub(super) fn origins(
        &self,
        items: &[ModelItem],
        workflow: &dyn Fn(u64) -> Option<String>,
    ) -> std::collections::HashMap<usize, String> {
        let users = self.nodes[self.range.clone()]
            .iter()
            .filter(|node| matches!(node.item, ModelItem::User { .. }));
        items
            .iter()
            .enumerate()
            .filter(|(_, item)| matches!(item, ModelItem::User { .. }))
            .zip(users)
            .filter_map(|((i, _), node)| {
                let role = if node.checkpoint {
                    "checkpoint".to_owned()
                } else {
                    workflow(node.seq).map(|kind| format!("workflow:{kind}"))?
                };
                Some((i, role))
            })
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
        self.candidate_with_sources(summary, None, &|_| None, &|_| None, false)
    }

    pub(crate) fn candidate_with_sources(
        &self,
        summary: &str,
        session_id: Option<&str>,
        recover: &dyn Fn(u64) -> Option<(u64, crate::tool::ToolResult)>,
        workflow: &dyn Fn(u64) -> Option<String>,
        can_read: bool,
    ) -> Result<super::candidate::CompactionCandidate<'a>, String> {
        let framed = super::evidence::frame_with_origins(
            summary,
            &self.nodes[self.range.clone()],
            session_id,
            recover,
            workflow,
            can_read,
        )?;
        super::candidate::CompactionCandidate::new(
            self.nodes,
            self.range.clone(),
            self.tokens,
            summary,
            framed,
        )
    }
}

#[cfg(test)]
pub(super) fn balanced(nodes: &[CompactionNode]) -> bool {
    compactable_range(nodes, 0..nodes.len()) && dangling_call_indices(nodes).is_empty()
}

/// 按顺序配对整段历史，定位没有收到对应结果的 ToolCall 节点索引。
/// 相比按全局 call_id 集合求差，按位置配对可正确处理跨轮复用同一 call_id 的历史。
pub(super) fn dangling_call_indices(nodes: &[CompactionNode]) -> HashSet<usize> {
    let mut pending = std::collections::HashMap::<&str, usize>::new();
    let mut dangling = HashSet::new();
    for (index, node) in nodes.iter().enumerate() {
        match &node.item {
            ModelItem::ToolCall(call) => {
                if let Some(previous) = pending.insert(call.id.as_str(), index) {
                    dangling.insert(previous);
                }
            }
            ModelItem::ToolResult(result) => {
                pending.remove(result.call_id.as_str());
            }
            ModelItem::User { .. } => {
                dangling.extend(pending.drain().map(|(_, idx)| idx));
            }
            _ => {}
        }
    }
    dangling.extend(pending.into_values());
    dangling
}

pub(super) fn compactable_range(all: &[CompactionNode], range: Range<usize>) -> bool {
    let Some(span) = all.get(range.clone()) else {
        return false;
    };
    let dangling = dangling_call_indices(all);
    let mut pending = std::collections::HashMap::<&str, usize>::new();
    for (offset, node) in span.iter().enumerate() {
        let index = range.start + offset;
        match &node.item {
            ModelItem::ToolCall(call) => {
                if let Some(previous) = pending.insert(call.id.as_str(), index)
                    && !dangling.contains(&previous)
                {
                    return false;
                }
            }
            ModelItem::ToolResult(result) => {
                if pending.remove(result.call_id.as_str()).is_none() {
                    return false;
                }
            }
            ModelItem::User { .. } => {
                pending.retain(|_, idx| !dangling.contains(idx));
                if !pending.is_empty() {
                    return false;
                }
            }
            _ => {}
        }
    }
    pending.values().all(|idx| dangling.contains(idx))
}

fn pair_dangling_calls(all: &[CompactionNode], range: Range<usize>) -> Vec<ModelItem> {
    let dangling = dangling_call_indices(all);
    let mut items = Vec::new();
    let mut names = std::collections::HashMap::new();
    for (offset, node) in all[range.clone()].iter().enumerate() {
        let index = range.start + offset;
        let mut item = node.item.clone();
        match &mut item {
            ModelItem::ToolCall(call) => {
                names.insert(call.id.clone(), call.name.clone());
            }
            ModelItem::ToolResult(result) => {
                if let Some(name) = names.remove(&result.call_id)
                    && result.tool_name.is_empty()
                {
                    result.tool_name = name;
                }
            }
            ModelItem::User { .. } => names.clear(),
            _ => {}
        }
        items.push(item);
        if let ModelItem::ToolCall(call) = &node.item
            && dangling.contains(&index)
        {
            items.push(ModelItem::ToolResult(crate::tool::ToolResult {
                blocks: Vec::new(),
                image_parts: Vec::new(),
                call_id: call.id.clone(),
                tool_name: call.name.clone(),
                output: serde_json::json!(crate::session::recovery::OUTCOME_UNKNOWN_TEXT),
                is_error: true,
            }));
        }
    }
    items
}
