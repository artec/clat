//! Session RPC adaptation. Target validation and lifecycle stay in Application.
use super::*;
use std::path::Path;

pub(super) fn dispatch(
    method: &str,
    params: &Map<String, Value>,
    shared: &Arc<ServeShared>,
) -> Option<Result<Value, RpcError>> {
    Some(match method {
        "session.list" if params.get("sidebar").and_then(Value::as_bool) == Some(true) => {
            with_app(shared, |app| app.sidebar_sessions()).map_err(app_error).map(|rows| {
                json!({"sessions": rows.iter().map(super::super::shapes::session_summary_json).collect::<Vec<_>>()})
            })
        }
        "session.list" => list(shared),
        "session.info" => Ok(info(shared)),
        "session.new" => select(None, shared),
        "session.switch" => required_str(params, "id").and_then(|id| select(Some(id), shared)),
        "session.fork_worktree" => fork_worktree(params, shared),
        "session.history" => dispatch_history(params, shared),
        "session.rename" => rename(params, shared),
        "session.rewind.check" | "session.rewind.send" => rewind(method, params, shared),
        "session.compact" => compact(params, shared),
        "session.delete" => delete(params, shared),
        _ => return None,
    })
}

fn list(shared: &Arc<ServeShared>) -> Result<Value, RpcError> {
    let mut sessions = with_app(shared, |app| app.list_sessions()).map_err(app_error)?;
    // The checkpoint list waits for turn/end before using a derived title.
    // In this project's conversation list only, use the active projection
    // while the first turn is still running. Never widen route metadata.
    for view in std::iter::once(shared.clone()).chain(shared.sessions.snapshot()) {
        let id = view
            .inner
            .lock()
            .expect("serve inner")
            .active_run
            .as_ref()
            .and_then(|run| run.session_id.clone());
        let Some(id) = id else { continue };
        if let Some(row) = sessions
            .iter_mut()
            .find(|s| s.id.as_str() == id && s.title.is_none())
            && let Ok(app) = view.app.try_lock()
            && app.current_session_id().as_ref() == Some(&row.id)
        {
            row.title = app.session_title();
        }
    }
    let rows = sessions
        .iter()
        .map(super::super::shapes::session_summary_json)
        .collect::<Vec<_>>();
    Ok(json!({"sessions":rows}))
}

fn fork_worktree(
    params: &Map<String, Value>,
    shared: &Arc<ServeShared>,
) -> Result<Value, RpcError> {
    let source = SessionId::new(required_str(params, "source")?);
    let child = SessionId::new(required_str(params, "child")?);
    let path = required_str(params, "path")?;
    with_app(shared, |app| {
        app.fork_worktree_session(&source, &child, Path::new(&path))
    })
    .map_err(app_error)?;
    Ok(json!({"session_id":child}))
}

fn info(shared: &Arc<ServeShared>) -> Value {
    // Read the identity, title and watermark together; a concurrent selection
    // must not splice fields from different conversations into one response.
    let mut value = with_app(shared, |app| {
        json!({
            "session_id": app.current_session_id().map(|id|id.as_str().to_owned()),
            "title": app.session_title(),
            "last_seq": app.committed_seq(),
        })
    });
    value["active_run"] = shared.active_run_info();
    value
}

fn select(id: Option<String>, shared: &Arc<ServeShared>) -> Result<Value, RpcError> {
    let switching = id.is_some();
    let outcome = with_app(shared, |app| {
        let outcome = match id {
            Some(id) => app.switch_session(SessionId::new(id)).map(|_| ()),
            None => app.new_session(),
        };
        // Publish under the same application lock used for draft admission,
        // including selection committed before post-commit cleanup failed.
        if outcome.is_ok()
            || outcome
                .as_ref()
                .is_err_and(ApplicationError::selection_changed)
        {
            shared.advance_selection_generation();
        }
        outcome
    });
    outcome.map_err(if switching { session_error } else { app_error })?;
    Ok(json!({}))
}

/// SL-C2：归档域两段式删除的 RPC 面。守卫（仅归档/定时规则/共享
/// 引用）全在 Application；`confirmed` 是第二段显式确认。删除的是
/// 当前打开（浏览中）的归档会话时，core 已把选择腾空到 Fresh——这里
/// 与 session.new 同款广播 selection notice，让其他客户端重同步。
fn delete(params: &Map<String, Value>, shared: &Arc<ServeShared>) -> Result<Value, RpcError> {
    let id = required_str(params, "id")?;
    let outcome = with_app(shared, |app| {
        let outcome = app.delete_session(
            &id,
            params.get("confirmed").and_then(Value::as_bool) == Some(true),
        );
        // Publish under the application lock, like `select`: the selection is
        // vacated before the stores are touched, so a later store failure
        // still leaves the Host switched (INV-SL8) and clients must resync.
        if outcome.as_ref().is_ok_and(|jumped_to_new| *jumped_to_new)
            || outcome
                .as_ref()
                .is_err_and(ApplicationError::selection_changed)
        {
            shared.advance_selection_generation();
        }
        outcome
    });
    let jumped_to_new = outcome.map_err(session_error)?;
    Ok(json!({ "deleted": true, "jumped_to_new": jumped_to_new }))
}

fn rename(params: &Map<String, Value>, shared: &Arc<ServeShared>) -> Result<Value, RpcError> {
    let id = SessionId::new(required_str(params, "id")?);
    let title = required_str(params, "title")?;
    match with_app(shared, |app| app.rename_selected_session(&id, &title)).map_err(app_error)? {
        crate::RenameOutcome::Renamed { .. } => Ok(json!({})),
        crate::RenameOutcome::NoSession => Err(RpcError::not_found("no matching active session")),
        crate::RenameOutcome::Invalid => Err(RpcError::bad_request(
            "title must be a non-empty single line",
        )),
    }
}

fn compact(params: &Map<String, Value>, shared: &Arc<ServeShared>) -> Result<Value, RpcError> {
    match params
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("start")
    {
        "start" => {
            if !shared.active_run_info().is_null() {
                return Err(RpcError::busy(
                    "history cannot be compacted while a run is active",
                ));
            }
            with_app(shared, |app| {
                if app.compaction_started_at().is_some() {
                    return Err(RpcError::busy("a compaction is already active"));
                }
                if app.current_session_id().is_none() {
                    return Err(RpcError::bad_request("no conversation to compact"));
                }
                let handle = app.compact_session().map_err(app_error)?;
                Ok(json!({"status":"started", "started": handle.started_at()}))
            })
        }
        "cancel" => Ok(json!({"status":if shared.cancel_compaction(){"cancelling"}else{"idle"}})),
        _ => Err(RpcError::bad_request(
            "session.compact action must be start or cancel",
        )),
    }
}

fn rewind(
    method: &str,
    params: &Map<String, Value>,
    shared: &Arc<ServeShared>,
) -> Result<Value, RpcError> {
    let id = SessionId::new(required_str(params, "id")?);
    let seq = params
        .get("seq")
        .and_then(Value::as_u64)
        .ok_or_else(|| RpcError::bad_request("message sequence required"))?;
    if !shared.active_run_info().is_null() || !shared.active_compaction_info().is_null() {
        return if method == "session.rewind.check" {
            Ok(json!({"eligible":false}))
        } else {
            Err(RpcError::busy("conversation is executing"))
        };
    }
    if method == "session.rewind.check" {
        let (revision, generation) = with_app(shared, |app| {
            app.check_last_turn_rewind(&id, seq)
                .map(|revision| (revision, shared.selection_generation()))
        })
        .map_err(app_error)?;
        return Ok(
            json!({"eligible":revision.is_some(),"revision":revision,"generation":generation}),
        );
    }
    let expected_generation = params
        .get("expected_selection_generation")
        .and_then(Value::as_u64);
    let revision = required_str(params, "revision")?;
    let text = required_str(params, "text")?;
    if text.trim().is_empty() || text.len() > 64 * 1024 {
        return Err(RpcError::bad_request(
            "replacement text must be nonempty and at most 64 KiB",
        ));
    }
    with_app(shared, |app| {
        if expected_generation != Some(shared.selection_generation()) {
            return Err(RpcError::bad_request("session selection changed"));
        }
        let outcome =
            app.rewind_and_enqueue(&id, seq, &revision, uuid::Uuid::new_v4().to_string(), &text);
        if outcome.is_ok()
            || outcome
                .as_ref()
                .is_err_and(ApplicationError::selection_changed)
        {
            shared.advance_selection_generation();
        }
        outcome.map_err(app_error)
    })?;
    super::super::inputs::dispatch_ready(shared);
    Ok(json!({"outcome":"queued"}))
}
