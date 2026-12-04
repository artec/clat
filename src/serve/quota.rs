//! Host RPC projection for console quota authorizations.
use super::{protocol::RpcError, state::ServeShared};
use serde_json::{Value, json};
use std::sync::Arc;

pub(crate) fn dispatch(
    method: &str,
    params: &Value,
    shared: &Arc<ServeShared>,
) -> Result<Value, RpcError> {
    let params = params
        .as_object()
        .ok_or_else(|| RpcError::bad_request("params must be an object"))?;
    let app = shared.app.lock().expect("application lock");
    match method {
        "quota.console.login" => {
            // provider 可选（默认 qianwen，向后兼容旧调用方）：qianwen =
            // 设备码流；bailian = 本地回调流。其余值拒绝。
            let provider = login_provider(params)?;
            let view = match provider {
                "qianwen" => app.console_login_start(),
                "bailian" => app.console_bailian_login_start(),
                _ => unreachable!("login_provider guards the value"),
            }
            .map_err(failure)?;
            serde_json::to_value(view).map_err(|_| RpcError::internal("console login unavailable"))
        }
        "quota.console.state" => {
            let provider = login_provider(params)?;
            Ok(match provider {
                "qianwen" => app.console_login_state(),
                "bailian" => app.console_bailian_login_state(),
                _ => unreachable!("login_provider guards the value"),
            })
        }
        "quota.console.cancel" => {
            let provider = login_provider(params)?;
            match provider {
                "qianwen" => app.console_login_cancel(),
                "bailian" => app.console_bailian_login_cancel(),
                _ => unreachable!("login_provider guards the value"),
            }
            Ok(json!({"cancelled": true}))
        }
        "quota.authorizations.get" => {
            let refresh = match params.get("refresh") {
                None => false,
                Some(Value::Bool(refresh)) => *refresh,
                _ => return Err(RpcError::bad_request("refresh must be a boolean")),
            };
            if params.keys().any(|field| field != "refresh") {
                return Err(RpcError::bad_request("unknown authorization query field"));
            }
            app.console_authorizations(refresh).map_err(failure)
        }
        "quota.authorizations.remove" => {
            let provider = params
                .get("provider")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::bad_request("provider required"))?;
            if params.len() != 1 {
                return Err(RpcError::bad_request("unknown authorization removal field"));
            }
            app.console_authorization_remove(provider)
                .map_err(failure)?;
            Ok(json!({"removed": true}))
        }
        "quota.tencent.key" => {
            let (secret_id, secret_key) = key_pair(params, "secret_id", "secret_key")?;
            app.console_set_tencent_key(secret_id, secret_key)
                .map_err(failure)?;
            Ok(json!({"saved": true}))
        }
        "quota.volcengine.key" => {
            let (access_key_id, secret_access_key) =
                key_pair(params, "access_key_id", "secret_access_key")?;
            app.console_set_volcengine_key(access_key_id, secret_access_key)
                .map_err(failure)?;
            Ok(json!({"saved": true}))
        }
        _ => Err(RpcError::bad_request("unknown quota method")),
    }
}

fn failure(error: crate::ApplicationError) -> RpcError {
    RpcError::bad_request(error.to_string())
}

/// 控制台 Key 落盘 RPC 的两字段提取（腾讯 SecretId/SecretKey、火山
/// AccessKeyID/SecretAccessKey 同形）。
fn key_pair<'a>(
    params: &'a serde_json::Map<String, Value>,
    first: &'static str,
    second: &'static str,
) -> Result<(&'a str, &'a str), RpcError> {
    let read = |name: &'static str| {
        params
            .get(name)
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::bad_request(format!("{name} required")))
    };
    Ok((read(first)?, read(second)?))
}

fn login_provider(params: &serde_json::Map<String, Value>) -> Result<&str, RpcError> {
    match params.get("provider") {
        None => Ok("qianwen"),
        Some(Value::String(provider)) if provider == "qianwen" || provider == "bailian" => {
            Ok(provider)
        }
        Some(_) => Err(RpcError::bad_request("provider must be qianwen or bailian")),
    }
}
