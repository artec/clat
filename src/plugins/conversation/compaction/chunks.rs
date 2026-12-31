//! Lossless, UTF-8 safe splitting before summarization; no per-item prefix truncation.
use super::*;

use serde_json::{Value, json};

fn record_template(item: &ModelItem, index: usize, origin: Option<&String>) -> (Value, String) {
    let (mut record, text) = match item {
        ModelItem::User { content } => (
            json!({"role":origin.map_or("user",String::as_str)}),
            content_text(content),
        ),
        ModelItem::Assistant { content, .. } => {
            (json!({"role":"assistant"}), content_text(content))
        }
        ModelItem::ToolCall(call) => (
            json!({"role":"tool_call","name":call.name,"id":call.id}),
            call.arguments.to_string(),
        ),
        ModelItem::ToolResult(result) => {
            let mut text = result
                .output
                .as_str()
                .map_or_else(|| result.output.to_string(), str::to_owned);
            if !result.image_parts.is_empty() {
                text.push('\n');
                text.push_str(&content_text(&result.image_parts));
            }
            (
                json!({"role":"tool_result","name":result.tool_name,"id":result.call_id,"is_error":result.is_error}),
                text,
            )
        }
        ModelItem::ProviderState(state) => (
            json!({"role":"state","provider":state.provider}),
            String::new(),
        ),
    };
    record["item"] = index.into();
    (record, text)
}

/// 单条消息分片所需的最小文本预算（覆盖角色/工具/来源等 JSON 封装开销）。
pub(super) fn min_fragment_budget(
    item: &ModelItem,
    index: usize,
    origin: Option<&String>,
) -> usize {
    let (mut record, _) = record_template(item, index, origin);
    record["part"] = 0.into();
    record["parts"] = 0.into();
    record["text"] = Value::String(String::new());
    (estimate_tokens_str(&record.to_string()) + 26).max(64)
}

/// 多图消息拆分到额外图片分包时的来源标注，保留角色、序号与工具上下文。
pub(super) fn image_group_label(
    item: &ModelItem,
    index: usize,
    origin: Option<&String>,
    group: usize,
    groups: usize,
) -> String {
    let (mut record, _) = record_template(item, index, origin);
    record["image_group"] = group.into();
    record["image_groups"] = groups.into();
    record.to_string()
}

/// Each line is independently attributable, including continuation fragments.
/// Count the JSON escaping before slicing, not just the source characters.
pub(super) fn fragments(
    item: &ModelItem,
    index: usize,
    budget: usize,
    origin: Option<&String>,
) -> Result<Vec<String>, String> {
    let (mut record, text) = record_template(item, index, origin);
    record["part"] = 0.into();
    record["parts"] = 0.into();
    record["text"] = Value::String(String::new());
    let available = budget
        .checked_sub(estimate_tokens_str(&record.to_string()) + 24)
        .filter(|n| *n >= 2)
        .ok_or("summary fragment metadata exceeds capacity")?;
    let slices = split_text(&text, available);
    record["parts"] = slices.len().into();
    Ok(slices
        .into_iter()
        .enumerate()
        .map(|(part, s)| {
            record["part"] = (part + 1).into();
            record["text"] = s.into();
            record.to_string()
        })
        .collect())
}

fn split_text(text: &str, budget: usize) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut cost = 0;
    let mut start = 0;
    for (index, ch) in text.char_indices() {
        let next = match ch {
            '"' | '\\' | '\n' | '\r' | '\t' => 2,
            ch if ch < ' ' => 6,
            ch if ch.is_ascii() => 1,
            _ => 4,
        };
        if cost + next > budget.saturating_mul(4) {
            parts.push(&text[start..index]);
            start = index;
            cost = 0;
        }
        cost += next;
    }
    parts.push(&text[start..]);
    parts
}

#[cfg(test)]
pub(super) fn units(items: &[ModelItem], budget: usize) -> Result<Vec<String>, String> {
    attributed_units(items, budget, &Default::default())
}
pub(super) fn attributed_units(
    items: &[ModelItem],
    budget: usize,
    origins: &std::collections::HashMap<usize, String>,
) -> Result<Vec<String>, String> {
    let mut units = Vec::new();
    for (index, item) in items.iter().enumerate() {
        units.extend(fragments(item, index, budget, origins.get(&index))?);
    }
    Ok(units)
}

#[cfg(test)]
pub(super) fn rendered_units(items: &[ModelItem], _active: bool) -> Vec<String> {
    units(items, usize::MAX / 8).unwrap()
}

pub(super) fn groups(units: Vec<String>, budget: usize) -> Result<Vec<Vec<String>>, String> {
    let mut groups = Vec::new();
    let mut current = Vec::new();
    let mut current_tokens = 0usize;
    for unit in units {
        let tokens = estimate_tokens_str(&unit);
        if tokens > budget {
            return Err(format!(
                "one complete summary unit needs {tokens} tokens, above the per-request budget of {budget}"
            ));
        }
        if current_tokens + tokens > budget && !current.is_empty() {
            groups.push(std::mem::take(&mut current));
            current_tokens = 0;
        }
        current_tokens += tokens;
        current.push(unit);
    }
    if !current.is_empty() {
        groups.push(current);
    }
    Ok(groups)
}
