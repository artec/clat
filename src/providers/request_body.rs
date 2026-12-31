//! Shared invariants at the last adapter boundary.
use crate::model::{
    MIN_FITTED_OUTPUT_LIMIT, ModelError, ModelProtocol, OUTPUT_LIMIT_KEYS, output_limit_value,
};
use crate::tool::ToolResult;
use serde_json::{Map, Value};

/// Resolve aliases after merging vendor options. The fitted request budget
/// remains an upper bound even if an extra value is null or names another key.
pub(super) fn bind_output_limit(
    body: &mut Map<String, Value>,
    protocol: ModelProtocol,
    fitted: Option<u32>,
) -> Result<(), ModelError> {
    let key = match protocol {
        ModelProtocol::OpenAiResponses => "max_output_tokens",
        ModelProtocol::OpenAiCompatible
            if body
                .get("max_completion_tokens")
                .is_some_and(|v| !v.is_null()) =>
        {
            "max_completion_tokens"
        }
        _ => "max_tokens",
    };
    let mut limit = fitted;
    for alias in OUTPUT_LIMIT_KEYS {
        let Some(value) = body.remove(alias).filter(|v| !v.is_null()) else {
            continue;
        };
        let requested = output_limit_value(&value)
            .filter(|n| protocol != ModelProtocol::OpenAiResponses || *n >= MIN_FITTED_OUTPUT_LIMIT)
            .ok_or_else(|| ModelError::request(format!("invalid output limit in `{alias}`")))?;
        limit = Some(limit.map_or(requested, |cap| cap.min(requested)));
    }
    if let Some(limit) = limit {
        body.insert(key.into(), limit.into());
    }
    Ok(())
}

/// Chat and Responses have no separate tool error field. Keep the original
/// output verbatim after the status and leave success payloads unchanged.
pub(super) fn tool_output_text(result: &ToolResult) -> String {
    let text = match &result.output {
        Value::String(text) => text.clone(),
        value => value.to_string(),
    };
    if result.is_error {
        format!("[is_error=true]\n{text}")
    } else {
        text
    }
}
