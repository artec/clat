//! Only the authenticated project adapter can exercise a saved copy grant.
use super::*;
use crate::application::DevelopmentService;
use serde_json::json;
use std::path::Path;

pub(super) fn dispatch(
    method: &str,
    value: &Value,
    shared: &Arc<ServeShared>,
) -> Result<Value, RpcError> {
    let service = {
        let app = shared.app.lock().expect("project");
        if !app.allows_copy_automation() {
            return Err(error("path_denied"));
        }
        app.development()?
    };
    let result = match method {
        "git.worktree.auto.set" if !value["expected"].is_object() => Err(error("invalid_request")),
        "git.worktree.auto.policy" | "git.worktree.auto.set" => service
            .managed_request(method, value)
            .map_err(|e| error(&e)),
        "git.worktree.auto.create" => create(shared, &service, value),
        _ => Err(error("invalid_request")),
    }?;
    if method == "git.worktree.auto.create"
        || (method == "git.worktree.auto.set"
            && result["enabled"] == true
            && result["cleanup"] == true)
    {
        schedule(shared);
    }
    Ok(result)
}

fn create(
    shared: &Arc<ServeShared>,
    service: &Arc<DevelopmentService>,
    value: &Value,
) -> Result<Value, RpcError> {
    let source = match value.get("routeId") {
        None | Some(Value::Null) => shared.clone(),
        Some(Value::String(id)) => shared.sessions.resolve(id)?,
        _ => return Err(error("invalid_request")),
    };
    let method = {
        let _mutation = source.rpc_mutations.lock().expect("source mutation");
        let app = source.app.lock().expect("source");
        if source.is_shutting_down()
            || value["selection"].as_u64() != Some(source.selection_generation())
            || app.current_session_id().is_some()
        {
            return Err(error("git_changed"));
        }
        if app.directory_in_use() {
            "git.worktree.auto.create"
        } else {
            "git.worktree.auto.retry"
        }
    };
    let task = service
        .managed_request(method, value)
        .map_err(|e| error(&e))?;
    let host = shared
        .host
        .lock()
        .expect("host")
        .upgrade()
        .ok_or_else(|| error("host_closed"))?;
    host.open_copy(&task)?;
    Ok(task)
}

pub(in crate::serve) fn sweep(shared: &Arc<ServeShared>, now: i64) -> Result<bool, RpcError> {
    // A fast response can settle before the browser connects to its destination.
    let cutoff = now.saturating_sub(60_000);
    let service = {
        let app = shared.app.lock().expect("source");
        if !app.allows_copy_automation() {
            return Ok(false);
        }
        app.development()?
    };
    let mut removed = 0;
    let mut pending = true;
    if shared.is_idle_for_takeover() {
        let rows = service
            .managed_request("git.worktree.auto.candidates", &json!({}))
            .map_err(|e| error(&e))?;
        let tasks = rows.as_array().ok_or_else(|| error("invalid_state"))?;
        pending = !tasks.is_empty();
        for task in tasks {
            if shared.is_shutting_down() || !shared.is_idle_for_takeover() || removed >= 3 {
                break;
            }
            if retire(shared, &service, task, cutoff).is_ok() {
                removed += 1;
            }
        }
    }
    Ok(pending)
}

// One coalescing timer for a source with copies. Sleeping never holds a
// workspace open. Shutdown disconnects the channel and wakes the worker.
pub(super) fn schedule(shared: &Arc<ServeShared>) {
    use std::sync::mpsc::{self, RecvTimeoutError, TrySendError};
    let mut slot = shared.copy_timer.lock().expect("copy timer");
    if shared.is_shutting_down() {
        return;
    }
    if let Some(tx) = slot.as_ref()
        && !matches!(tx.try_send(()), Err(TrySendError::Disconnected(_)))
    {
        return;
    }
    let (tx, rx) = mpsc::sync_channel(1);
    let source = Arc::downgrade(shared);
    let worker = std::thread::Builder::new()
        .name("clat-copy-cleanup".into())
        .spawn(move || {
            let mut next = std::time::Instant::now() + Duration::from_secs(60);
            loop {
                match rx.recv_timeout(next.saturating_duration_since(std::time::Instant::now())) {
                    Err(RecvTimeoutError::Disconnected) => return,
                    Ok(()) => continue,
                    Err(RecvTimeoutError::Timeout) => {}
                }
                let Some(source) = source.upgrade() else {
                    return;
                };
                if source.is_shutting_down() {
                    return;
                }
                let result = sweep(&source, super::super::state::now_ms());
                next = std::time::Instant::now() + Duration::from_secs(60);
                if result.unwrap_or(false) {
                    continue;
                }
                let mut timer = source.copy_timer.lock().expect("copy timer");
                if rx.try_recv().is_err() {
                    timer.take();
                    return;
                }
            }
        });
    if let Ok(worker) = worker {
        *slot = Some(tx);
        shared.register_worker(worker);
    }
}

fn retire(
    shared: &Arc<ServeShared>,
    service: &Arc<DevelopmentService>,
    task: &Value,
    cutoff: i64,
) -> Result<(), RpcError> {
    let cwd = task["cwd"].as_str().ok_or_else(|| error("path_denied"))?;
    let child = task["child"]
        .as_str()
        .ok_or_else(|| error("invalid_state"))?;
    let eligible = || {
        shared
            .app
            .lock()
            .expect("source")
            .can_retire_copy(cwd, child, cutoff)
    };
    if !eligible() {
        return Err(error("git_busy"));
    }
    let mut args = json!({"operationId":task["operationId"],"action":"cleanup","path":task["path"],
        "requestId":uuid::Uuid::new_v4().to_string(),"confirmed":true});
    let view = service
        .managed_request("git.worktree.review", &args)
        .map_err(|e| error(&e))?;
    args["confirmation"] = view["confirmation"].clone();
    let host = shared
        .host
        .lock()
        .expect("host")
        .upgrade()
        .ok_or_else(|| error("host_closed"))?;
    if let Some(target) = host.route_for_root(Path::new(cwd)) {
        if !target.is_idle_for_takeover() {
            return Err(error("git_busy"));
        }
        match target.sessions.snapshot().as_slice() {
            [] => {}
            [only] if only.bound_session_id.as_deref() == Some(child) => {
                super::super::session_routes::dispatch(
                    "session.release",
                    &json!({"route_id":only.session_route}),
                    &target,
                )?;
            }
            _ => return Err(error("git_busy")),
        }
    }
    host.with_managed_result(shared, &view, || {
        if !eligible() {
            return Err(error("git_busy"));
        }
        service
            .managed_request("git.worktree.auto.remove", &args)
            .map_err(|e| error(&e))
    })?;
    Ok(())
}
