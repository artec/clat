//! Optional session-scoped transport. Each prefix carries the existing v1
//! single-session stream, never a multiplex of otherwise ambiguous frames.
use super::protocol::{self, RpcError};
use super::state::ServeShared;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(super) struct Routes {
    entries: Mutex<BTreeMap<String, Arc<ServeShared>>>,
    // Only protects mounting and retiring routes. Run admission, cancellation
    // and SSE never wait for another session's plugin setup or worker join.
    transition: Mutex<()>,
}

impl Routes {
    pub(super) fn transitioning(&self) -> bool {
        self.transition.try_lock().is_err()
    }

    pub(super) fn wait_for_mount(&self) {
        drop(self.transition.lock().expect("session mount"));
    }

    pub(super) fn resolve_http(
        &self,
        method: &str,
        tail: &str,
    ) -> Option<(Arc<ServeShared>, String)> {
        let (id, path) = tail.split_once('/')?;
        let path = format!("/{path}");
        let allowed = match method {
            "GET" => path == "/api/events" || super::attachment_read_id(&path).is_some(),
            "POST" => {
                super::draft_upload_scope(&path).is_some()
                    || (!super::history_archives::handles(&path)
                        && path
                            .strip_prefix("/api/")
                            .is_some_and(|m| protocol::RPC_METHODS.contains(&m)))
            }
            _ => false,
        };
        if !allowed {
            return None;
        }
        Some((self.resolve(id).ok()?, path))
    }

    pub(super) fn snapshot(&self) -> Vec<Arc<ServeShared>> {
        self.entries
            .lock()
            .expect("session routes")
            .values()
            .cloned()
            .collect()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.entries.lock().expect("session routes").is_empty()
    }

    pub(super) fn resolve(&self, id: &str) -> Result<Arc<ServeShared>, RpcError> {
        self.entries
            .lock()
            .expect("session routes")
            .get(id)
            .cloned()
            .ok_or_else(|| RpcError::not_found("inactive session route"))
    }

    fn release(&self, id: &str) -> Result<Value, RpcError> {
        let mut entries = self.entries.lock().expect("session routes");
        let route = entries
            .get(id)
            .ok_or_else(|| RpcError::not_found("inactive session route"))?;
        if Arc::strong_count(route) != 1
            || route.local_subscriber_count() != 0
            || !route.is_idle_for_takeover()
        {
            return Err(RpcError::busy("session route in use"));
        }
        let route = entries.remove(id).expect("checked session route");
        drop(entries);
        route.mark_shutting_down();
        route.drain_workers();
        Ok(json!({"released":true}))
    }
}

pub(super) fn validate(shared: &ServeShared, method: &str, params: &Value) -> Result<(), RpcError> {
    if shared.session_route.is_none() {
        return Ok(());
    }
    if matches!(method, "prompt.send" | "steer.send")
        && params
            .get("clientMessageId")
            .and_then(Value::as_str)
            .is_none_or(|id| id.trim().is_empty())
    {
        return Err(RpcError::bad_request("missing clientMessageId"));
    }
    match method {
        "session.info" | "session.history" | "session.compact" | "draft.open"
        | "permission.set" | "prompt.send" | "input.pending" | "input.image" | "input.submit"
        | "input.update" | "input.recall" | "input.delete" | "approval.respond"
        | "question.respond" => Ok(()),
        "steer.send" | "run.cancel" | "input.interject" | "input.interrupt"
            if params
                .get("expectedTurn")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty()) =>
        {
            Ok(())
        }
        _ => Err(RpcError::bad_request(
            "unsupported or untargeted session operation",
        )),
    }
}

pub(super) fn dispatch(
    method: &str,
    params: &Value,
    parent: &Arc<ServeShared>,
) -> Result<Value, RpcError> {
    let object = params
        .as_object()
        .ok_or_else(|| RpcError::bad_request("invalid session params"))?;
    if method == "session.routes" {
        let routes = parent
            .sessions
            .snapshot()
            .iter()
            .map(|s| describe(s))
            .collect::<Vec<_>>();
        return Ok(json!({"routes":routes}));
    }
    let _mutation = parent
        .rpc_mutations
        .lock()
        .expect("session route admission");
    let _transition = parent
        .sessions
        .transition
        .try_lock()
        .map_err(|_| RpcError::busy("session mount in progress"))?;
    drop(_mutation);
    if parent.is_shutting_down() {
        return Err(RpcError::busy("host stopping"));
    }
    if method == "session.release" {
        return parent
            .sessions
            .release(&protocol::required_str(object, "route_id")?);
    }
    let id = match (params.get("id"), params.get("fresh")) {
        (Some(Value::String(s)), None) if !s.is_empty() => Some(crate::SessionId::new(s.clone())),
        (None, Some(Value::Bool(true))) => None,
        _ => return Err(RpcError::bad_request("provide either id or fresh=true")),
    };
    if let Some(id) = &id {
        for route in parent.sessions.snapshot() {
            if route
                .app
                .lock()
                .expect("session")
                .current_session_id()
                .as_ref()
                == Some(id)
            {
                return Ok(describe(&route));
            }
        }
    }
    let mount = parent
        .app
        .lock()
        .expect("project")
        .prepare_session_mount(id)
        .map_err(protocol::app_error)?;
    mount_route(parent, mount.mount().map_err(protocol::app_error)?)
}

fn mount_route(
    parent: &Arc<ServeShared>,
    app: crate::TrustedProjectApplication,
) -> Result<Value, RpcError> {
    let mut child = ServeShared::new(Arc::new(Mutex::new(app)), parent.token.clone(), parent.port);
    let token = uuid::Uuid::new_v4().to_string();
    child.session_route = Some(token.clone());
    child.queue_frames = parent.queue_frames;
    child.host = Mutex::new(parent.host.lock().expect("host").clone());
    child.notification_scope =
        Mutex::new(parent.notification_scope.lock().expect("workspace").clone());
    let child = Arc::new(child);
    child.spawn_notice_forwarder();
    let mut entries = parent.sessions.entries.lock().expect("session routes");
    if parent.is_shutting_down() {
        child.mark_shutting_down();
        return Err(RpcError::busy("host stopping"));
    }
    entries.insert(token, child.clone());
    drop(entries);
    Ok(describe(&child))
}

fn describe(shared: &ServeShared) -> Value {
    let app = shared.app.lock().expect("session");
    let id = app.current_session_id().map(|id| id.to_string());
    let seq = app.committed_seq();
    drop(app);
    let approvals = !shared.pending.lock().expect("approval").is_empty();
    let questions = !shared.questions.0.lock().expect("question").is_empty();
    let workspace = shared.notification_scope.lock().expect("workspace").clone();
    let route = shared.session_route.as_deref().expect("scoped session");
    json!({
        "route_id":route,"api_prefix":format!("/workspace/{workspace}/session/{route}"),
        "session_id":id,
        "last_seq":seq,
        "active_run":shared.active_run_info(),
        "approval_pending":approvals,
        "question_pending":questions
    })
}
