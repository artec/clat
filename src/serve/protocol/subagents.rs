use super::*;

pub(super) fn dispatch(
    method: &str,
    params: &Map<String, Value>,
    shared: &Arc<ServeShared>,
) -> Option<Result<Value, RpcError>> {
    match method {
        "subagent.list" => Some(with_app(shared, |app| {
            check_session(app, params)?;
            let view = app.subagent_list().map_err(app_error)?;
            serde_json::to_value(view).map_err(|error| RpcError::internal(error.to_string()))
        })),
        "subagent.cancel" => Some(with_app(shared, |app| {
            check_session(app, params)?;
            let child = required_str(params, "childSessionId")?;
            app.cancel_subagent(&child)
                .map(|cancelled| json!({"cancelled": cancelled}))
                .map_err(app_error)
        })),
        _ => None,
    }
}

fn check_session(
    app: &crate::TrustedProjectApplication,
    params: &Map<String, Value>,
) -> Result<(), RpcError> {
    if let Some(expected) = params.get("sessionId") {
        let current = app.current_session_id();
        let matches = match expected {
            Value::Null => current.is_none(),
            Value::String(expected) => current.as_ref().is_some_and(|id| id.as_str() == expected),
            _ => return Err(RpcError::bad_request("sessionId must be a string or null")),
        };
        if !matches {
            return Err(RpcError::bad_request("selected session changed"));
        }
    }
    Ok(())
}
