//! Project route and typed error translation only. Policy and CAS live in core.
use super::protocol::{ErrorCode, RpcError, app_error, with_app};
use super::state::ServeShared;
use crate::application::prompts::Save;
use serde_json::{Map, Value};
use std::sync::Arc;

pub(super) fn dispatch(
    method: &str,
    params: &Map<String, Value>,
    shared: &Arc<ServeShared>,
) -> Result<Value, RpcError> {
    let result = if method == "prompt.settings.get" {
        with_app(shared, |app| app.prompt_settings())
    } else {
        let mut fields = params.clone();
        fields.remove("expected_selection_generation");
        let request = serde_json::from_value::<Save>(Value::Object(fields)).map_err(|_| {
            let message = crate::i18n::UiMessage::new("prompts.invalid");
            let mut error = RpcError::bad_request(message.english()).with_presentation(message);
            error.code = ErrorCode::PromptInvalid;
            error
        })?;
        with_app(shared, |app| app.save_prompts(request))
    };
    let view = result.map_err(|e| {
        let mut error = app_error(e);
        error.code = match error.presentation.as_ref().map(|m| m.key.as_str()) {
            Some("prompts.conflict") => ErrorCode::PromptConflict,
            Some("prompts.limit") => ErrorCode::PromptLimit,
            Some("prompts.invalid" | "prompts.unavailable") => ErrorCode::PromptInvalid,
            _ => error.code,
        };
        error
    })?;
    serde_json::to_value(view).map_err(|e| RpcError::internal(e.to_string()))
}
pub(super) fn command(parts: Vec<crate::i18n::UiMessage>) -> Value {
    serde_json::json!({"kind":"prompts","message":crate::i18n::views::render_parts(crate::i18n::LocaleContext::default(), &parts),"presentation":parts})
}
