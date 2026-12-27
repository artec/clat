//! Authenticated human development adapter; no session selection/run lock is held during I/O.
use super::{protocol::RpcError, state::ServeShared};
use serde_json::Value;
use std::{io::Write, net::TcpStream, sync::Arc, time::Duration};
mod automatic;
#[cfg(test)]
pub(super) use automatic::sweep;
pub(super) fn dispatch(
    method: &str,
    value: &Value,
    shared: &Arc<ServeShared>,
) -> Result<Value, RpcError> {
    if shared.is_shutting_down() {
        return Err(error("host_closed"));
    }
    if method.starts_with("git.worktree.auto.") {
        return automatic::dispatch(method, value, shared);
    }
    let intent = if method == "git.worktree.apply" {
        &value["intent"]
    } else {
        value
    };
    if matches!(method, "git.worktree.preview" | "git.worktree.apply")
        && intent["action"] == "managed"
    {
        return create_managed(method, value, intent, shared);
    }
    let (service, model) = {
        let app = shared.app.lock().expect("application");
        let service = app.development()?;
        let model = if method == "git.start"
            && matches!(value["action"].as_str(), Some("commit" | "generate"))
        {
            app.development_commit_model(crate::application::GitModel::generates_message(value))
                .ok()
        } else {
            None
        };
        (service, model)
    };
    if method == "git.worktree.finish" {
        return finish_managed(&service, shared, value);
    }
    let request = || {
        service
            .request(method, value.clone(), model)
            .map_err(|e| error(&e))
    };
    if method == "git.worktree.apply" && value["intent"]["action"] == "remove" {
        let path = value["intent"]["path"]
            .as_str()
            .ok_or_else(|| error("path_denied"))?;
        let host = shared.host.lock().expect("host link").upgrade();
        if let Some(host) = host {
            let validate = || {
                let preview = service
                    .request("git.worktree.preview", value["intent"].clone(), None)
                    .map_err(|reason| error(&reason))?;
                if preview["confirmation"] != value["confirmation"] {
                    return Err(error("git_changed"));
                }
                Ok(())
            };
            return host.with_worktree_removal(std::path::Path::new(path), validate, request);
        }
    }
    let mut result = request()?;
    annotate_worktree_result(method, shared, &mut result);
    Ok(result)
}

fn annotate_worktree_result(method: &str, shared: &Arc<ServeShared>, result: &mut Value) {
    if method == "git.worktree.review" {
        let host = shared.host.lock().expect("host link").upgrade();
        if let Some(host) = host {
            host.annotate_review(result);
        }
    }
    if method == "git.worktree.list" {
        if result["trees"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| row["task"]["automatic"] == true))
        {
            automatic::schedule(shared);
        }
        let host = shared.host.lock().expect("host link").upgrade();
        if let Some(host) = host {
            host.annotate_worktrees(result);
        }
    }
}

fn finish_managed(
    service: &Arc<crate::application::DevelopmentService>,
    shared: &Arc<ServeShared>,
    value: &Value,
) -> Result<Value, RpcError> {
    let view = service
        .managed_request("git.worktree.preflight", value)
        .map_err(|e| error(&e))?;
    if view["done"] == true {
        return Ok(view);
    }
    let host = shared
        .host
        .lock()
        .expect("host link")
        .upgrade()
        .ok_or_else(|| error("host_closed"))?;
    host.with_managed_result(shared, &view, || {
        service
            .managed_request("git.worktree.finish", value)
            .map_err(|e| error(&e))
    })
}

fn create_managed(
    method: &str,
    value: &Value,
    intent: &Value,
    shared: &Arc<ServeShared>,
) -> Result<Value, RpcError> {
    let _mutation = shared.rpc_mutations.lock().expect("source mutation");
    let service = shared.app.lock().expect("source").development()?;
    // 已落账的托管创建按原记录幂等重放，不因源会话后续新增轮次或归档误杀重试。
    let recorded = method == "git.worktree.apply"
        && value["operationId"].as_str().is_some_and(|op| {
            service
                .managed_request(
                    "git.worktree.operation",
                    &serde_json::json!({"managed":true,"operationId":op}),
                )
                .is_ok()
        });
    if !recorded && let Some(id) = intent["sourceSession"].as_str() {
        let actual = shared
            .app
            .lock()
            .expect("source")
            .managed_boundary(&crate::SessionId::new(id))?;
        if intent["sourceBoundary"] != actual {
            return Err(error("git_changed"));
        }
    }
    service
        .managed_request(method, value)
        .map_err(|e| error(&e))
}
fn error(reason: &str) -> RpcError {
    RpcError::bad_request(reason.to_owned()).with_presentation(
        crate::application::DevelopmentService::error_presentation(reason),
    )
}

pub(super) fn stream(stream: &mut TcpStream, path: &str, shared: &Arc<ServeShared>) {
    let parts: Vec<_> = path
        .trim_start_matches("/api/terminal/")
        .split('/')
        .collect();
    if parts.len() != 2 {
        return;
    }
    let id = parts[0];
    let Ok(mut offset) = parts[1].parse::<u64>() else {
        return;
    };
    let service = shared.app.lock().expect("application").development();
    let service = match service {
        Ok(service) => service,
        Err(error) => {
            let _ = super::write_json(
                stream,
                400,
                super::protocol::rpc_result_json(&Err(error.into())),
            );
            return;
        }
    };
    if service.terminal_output(id, offset).is_err() {
        return;
    }
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    if super::http::write_sse_head(stream).is_err() {
        return;
    }
    let mut heartbeat = std::time::Instant::now();
    while !shared.is_shutting_down() {
        // Event-driven pickup: wake on append/output_done/closed, bounded by
        // this timeout so shutdown detection and heartbeats stay responsive.
        let _ = service.terminal_wait(id, offset, Duration::from_millis(250));
        let Ok(chunk) = service.terminal_output(id, offset) else {
            break;
        };
        let end = chunk["offset"].as_u64().unwrap_or(offset);
        if end != offset || chunk["reset"] == true || chunk["ended"] == true {
            if writeln!(stream, "event: terminal\ndata: {chunk}\n")
                .and_then(|_| stream.flush())
                .is_err()
            {
                break;
            }
            offset = end;
            if chunk["ended"] == true {
                break;
            }
        } else if heartbeat.elapsed() > Duration::from_secs(10) {
            if stream
                .write_all(b": heartbeat\n\n")
                .and_then(|_| stream.flush())
                .is_err()
            {
                break;
            }
            heartbeat = std::time::Instant::now();
        }
    }
}
