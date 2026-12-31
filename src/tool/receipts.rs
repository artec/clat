//! Shorten exact argument echoes on the disposable request copy only.
//! Never depend on the live tail: it can change while this pair stays in history.
use super::{PluginId, ToolCall, ToolRegistry, ToolResult};
use crate::ModelItem;
use serde_json::{Value, json};
use std::collections::HashMap;

impl ToolRegistry {
    pub(crate) fn project_receipts(&self, items: &mut [ModelItem]) {
        let Ok(state) = self.inner.read() else { return };
        project_pairs(items, |name| {
            state.by_name.get(name).map(|entry| entry.owner)
        });
    }
}

fn project_pairs(items: &mut [ModelItem], owner: impl Fn(&str) -> Option<PluginId>) {
    // A single assistant message can issue several calls before any results.
    let mut pending = HashMap::new();
    for item in items {
        match item {
            ModelItem::User { .. } | ModelItem::Assistant { .. } => pending.clear(),
            ModelItem::ToolCall(call) if !call.id.is_empty() => {
                pending
                    .entry(call.id.as_str())
                    .and_modify(|c| *c = None)
                    .or_insert(Some(&*call));
            }
            ModelItem::ToolResult(result) => {
                if let Some(Some(call)) = pending.remove(result.call_id.as_str())
                    && let Some(plugin) = owner(&call.name)
                    && let Some(output) = receipt(plugin, call, result)
                {
                    result.output = output;
                }
            }
            _ => {}
        }
    }
}

fn receipt(plugin: PluginId, call: &ToolCall, result: &ToolResult) -> Option<Value> {
    if result.is_error
        || !result.blocks.is_empty()
        || !result.image_parts.is_empty()
        || (!result.tool_name.is_empty() && result.tool_name != call.name)
    {
        return None;
    }
    let shorten = match (plugin.as_str(), call.name.as_str()) {
        ("builtin.todo", "todo_write") => todo,
        ("builtin.goal", "update_goal") => goal,
        ("builtin.task", "update_task") => task,
        _ => return None,
    };
    // Replayed results are JSON text with no tool name. Preserve the wire
    // representation and leave noncanonical text (e.g. duplicate keys) alone.
    let text = result.output.as_str();
    let mut value = match text {
        Some(s) => serde_json::from_str::<Value>(s).ok()?,
        None => result.output.clone(),
    };
    let original = value.to_string();
    if text.is_some_and(|s| s != original) {
        return None;
    }
    shorten(&call.arguments, &mut value)?;
    let shorter = value.to_string();
    if shorter.len() >= original.len() {
        return None;
    }
    Some(if text.is_some() {
        Value::String(shorter)
    } else {
        value
    })
}

fn todo(args: &Value, output: &mut Value) -> Option<()> {
    let count = args["todos"].as_array()?.len();
    if output["ok"] != true
        || output["todos"] != args["todos"]
        || output.get("count").is_some()
        || output.get("todos_as_submitted").is_some()
    {
        return None;
    }
    output.as_object_mut()?.remove("todos")?;
    output["todos_as_submitted"] = json!(true);
    output["count"] = json!(count);
    Some(())
}

fn goal(args: &Value, output: &mut Value) -> Option<()> {
    // A blocked goal may still carry the previous round's lastResult.
    match (
        args["operation"].as_str()?,
        output["goal"]["phase"].as_str()?,
    ) {
        ("progress", "active") | ("complete", "complete") => {}
        _ => return None,
    }
    let summary = args["summary"].as_str()?;
    if output["ok"] != true
        || output["goal"]["lastResult"] != summary
        || output["goal"].get("lastResultFrom").is_some()
    {
        return None;
    }
    output["goal"].as_object_mut()?.remove("lastResult")?;
    output["goal"]["lastResultFrom"] = json!("summary");
    Some(())
}

fn task(args: &Value, output: &mut Value) -> Option<()> {
    if output["id"] != args["task_id"].as_str()?
        || !output["revision"].is_u64()
        || !output["phase"].is_string()
        || output.get("bounded_view").is_some()
        || output.get("progress_from_call").is_some()
    {
        return None;
    }
    let progress = output.get_mut("progress")?.as_object_mut()?;
    let mut echoed = Vec::new();
    for key in ["steps", "questions", "next"] {
        let submitted = &args["progress"][key];
        if (submitted.as_array().is_some_and(|a| !a.is_empty())
            || submitted.as_str().is_some_and(|s| !s.is_empty()))
            && progress.get(key) == Some(submitted)
        {
            progress.remove(key);
            echoed.push(key);
        }
    }
    if echoed.is_empty() {
        return None;
    }
    output["progress_from_call"] = json!(echoed);
    Some(())
}

#[cfg(test)]
mod tests;
