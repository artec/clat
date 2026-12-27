//! Optional session-scoped transport. Each prefix carries the existing v1
//! single-session stream, never a multiplex of otherwise ambiguous frames.
use super::protocol::{self, RpcError};
use super::state::ServeShared;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(super) struct Idle {
    since: Instant,
    connected_once: bool,
}

impl Default for Idle {
    fn default() -> Self {
        Self {
            since: Instant::now(),
            connected_once: false,
        }
    }
}

impl Idle {
    pub(super) fn touch(&mut self) {
        self.since = Instant::now();
    }

    pub(super) fn disconnected(&mut self) {
        self.touch();
        self.connected_once = true;
    }

    fn eligible(&self, now: Instant, pressure: bool) -> bool {
        (pressure && self.connected_once)
            || now.saturating_duration_since(self.since) >= Duration::from_secs(60)
    }
}

#[derive(Default)]
pub(super) struct Routes {
    entries: Mutex<BTreeMap<String, Arc<ServeShared>>>,
    // Only protects mounting and retiring routes. Run admission, cancellation
    // and SSE never wait for another session's plugin setup or worker join.
    transition: Mutex<()>,
    // Shutdown joins all retirements without serializing unrelated mounts.
    retiring: std::sync::RwLock<()>,
}

impl Routes {
    pub(super) fn transitioning(&self) -> bool {
        self.transition.try_lock().is_err() || self.retiring.try_write().is_err()
    }

    pub(super) fn wait_for_mount(&self) {
        let _mount = self.transition.lock().expect("session mount");
        drop(self.retiring.write().expect("session retirement"));
    }

    fn parse_http_path<'a>(method: &str, tail: &'a str) -> Option<(&'a str, String)> {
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
        allowed.then_some((id, path))
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn resolve_http(
        &self,
        method: &str,
        tail: &str,
    ) -> Option<(Arc<ServeShared>, String)> {
        let (id, path) = Self::parse_http_path(method, tail)?;
        Some((self.resolve(id).ok()?, path))
    }

    /// 在单次路由表锁内原子解析并获取连接许可，准确区分 404 失效与 409 连接满额。
    pub(super) fn admit_http(
        &self,
        method: &str,
        tail: &str,
    ) -> Result<(Arc<ServeShared>, String, super::state::ConnectionPermit), (u16, RpcError)> {
        let not_found = || (404, RpcError::not_found("inactive session route"));
        let (id, path) = Self::parse_http_path(method, tail).ok_or_else(not_found)?;
        let entries = self.entries.lock().expect("session routes");
        let route = entries.get(id).cloned().ok_or_else(not_found)?;
        if route.is_shutting_down() {
            return Err(not_found());
        }
        let permit = route
            .try_connection_permit()
            .ok_or_else(|| (409, RpcError::busy("session unavailable")))?;
        Ok((route, path, permit))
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

    pub(super) fn take_all(&self) -> Vec<Arc<ServeShared>> {
        std::mem::take(&mut *self.entries.lock().expect("session routes"))
            .into_values()
            .collect()
    }

    fn detach(
        &self,
        id: &str,
        automatic: Option<(Instant, bool)>,
    ) -> Result<Arc<ServeShared>, RpcError> {
        let route = self.resolve(id)?;
        let _mutation = if automatic.is_some() {
            route
                .rpc_mutations
                .try_lock()
                .map_err(|_| RpcError::busy("session route in use"))?
        } else {
            route.rpc_mutations.lock().expect("session mutation")
        };
        if route.local_subscriber_count() != 0 || !route.is_idle_for_takeover() {
            return Err(RpcError::busy("session route in use"));
        }
        // Serialize HTTP admission with retirement, independently of the
        // mutation lock (startup cancellation must also reach this route).
        let mut entries = self.entries.lock().expect("session routes");
        if route.has_connections()
            || automatic.is_some_and(|(now, pressure)| {
                !route
                    .route_idle
                    .lock()
                    .expect("route idle")
                    .eligible(now, pressure)
            })
        {
            return Err(RpcError::busy("session route in use"));
        }
        route.mark_shutting_down();
        entries
            .remove(id)
            .ok_or_else(|| RpcError::not_found("inactive session route"))
    }
}

pub(super) fn route_http(
    stream: &mut std::net::TcpStream,
    request: &mut super::http::HttpRequestHead,
    shared: Arc<ServeShared>,
) -> Option<(Arc<ServeShared>, Option<super::state::ConnectionPermit>)> {
    if let Some(tail) = request.path.strip_prefix("/session/") {
        return match shared.sessions.admit_http(&request.method, tail) {
            Ok((route, path, permit)) => {
                request.path = path;
                Some((route, Some(permit)))
            }
            Err((status, error)) => {
                let _ = super::write_json(stream, status, protocol::rpc_result_json(&Err(error)));
                None
            }
        };
    }
    Some((shared, None))
}

pub(super) fn validate(shared: &ServeShared, method: &str, params: &Value) -> Result<(), RpcError> {
    if shared.session_route.is_none() {
        return Ok(());
    }
    if shared.is_shutting_down() {
        return Err(RpcError::not_found("inactive session route"));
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
        "workbench.info" | "session.info" | "session.history" | "session.compact"
        | "session.rename" | "draft.open" | "permission.set" | "prompt.send" | "input.pending"
        | "input.image" | "input.submit" | "input.update" | "input.recall" | "input.delete"
        | "approval.respond" | "question.respond" => Ok(()),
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
    if method == "session.routes" {
        let routes = parent
            .sessions
            .snapshot()
            .iter()
            .map(|s| describe(s))
            .collect::<Vec<_>>();
        return Ok(
            json!({"routes":routes, "primary_subscribers":parent.local_subscriber_count(),
            "primary_running":!parent.active_run_info().is_null()}),
        );
    }
    mount_or_release(method, params, parent, None)
}

fn mount_or_release(
    method: &str,
    params: &Value,
    parent: &Arc<ServeShared>,
    reserved: Option<crate::SessionId>,
) -> Result<Value, RpcError> {
    let result = try_mount_or_release(method, params, parent, reserved.clone());
    if method == "session.open"
        && result.as_ref().is_err_and(|e| {
            e.presentation
                .as_ref()
                .is_some_and(|msg| msg.key == "session.runtime_limit")
        })
        && make_room(parent)?
    {
        return try_mount_or_release(method, params, parent, reserved);
    }
    result
}

fn try_mount_or_release(
    method: &str,
    params: &Value,
    parent: &Arc<ServeShared>,
    reserved: Option<crate::SessionId>,
) -> Result<Value, RpcError> {
    let object = params
        .as_object()
        .ok_or_else(|| RpcError::bad_request("invalid session params"))?;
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
        let child = parent
            .sessions
            .detach(&protocol::required_str(object, "route_id")?, None)?;
        let _retiring = parent.sessions.retiring.read().expect("session retirement");
        drop(_transition);
        close_route(&child)?;
        return Ok(json!({"released":true}));
    }
    if let Some(id) = reserved {
        if let Some(route) = parent
            .sessions
            .snapshot()
            .into_iter()
            .find(|s| s.bound_session_id.as_deref() == Some(id.as_str()))
        {
            return Ok(reuse(&route));
        }
        let mount = parent
            .app
            .lock()
            .expect("project")
            .prepare_reserved_mount(id)
            .map_err(protocol::app_error)?;
        return mount_route(parent, mount.mount().map_err(protocol::app_error)?);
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
                return Ok(reuse(&route));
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

fn reuse(route: &ServeShared) -> Value {
    // Reserve the interval between returning a route and its next SSE connection.
    *route.route_idle.lock().expect("route idle") = Idle::default();
    describe(route)
}

fn retire_idle(
    parent: &Arc<ServeShared>,
    child: &ServeShared,
    now: Instant,
    pressure: bool,
) -> Result<bool, RpcError> {
    if child.has_connections()
        || !child
            .route_idle
            .lock()
            .expect("route idle")
            .eligible(now, pressure)
    {
        return Ok(false);
    }
    let Ok(mutation) = parent.rpc_mutations.try_lock() else {
        return Ok(false);
    };
    let Ok(transition) = parent.sessions.transition.try_lock() else {
        return Ok(false);
    };
    drop(mutation);
    if parent.is_shutting_down() {
        return Ok(false);
    }
    let id = child.session_route.as_deref().expect("child route");
    let Ok(route) = parent.sessions.detach(id, Some((now, pressure))) else {
        return Ok(false);
    };
    let _retiring = parent.sessions.retiring.read().expect("session retirement");
    drop(transition);
    close_route(&route)?;
    Ok(true)
}

pub(super) fn sweep_idle(parent: &Arc<ServeShared>, now: Instant) {
    for child in parent.sessions.snapshot() {
        if let Err(error) = retire_idle(parent, &child, now, false) {
            eprintln!("session retirement: {}", error.message);
        }
    }
}

fn make_room(parent: &Arc<ServeShared>) -> Result<bool, RpcError> {
    let local = parent.app.lock().expect("project").project_routes_full();
    let host = parent.host.lock().expect("host").upgrade();
    let projects = if !local && let Some(host) = host {
        host.mounted_routes()
    } else {
        vec![parent.clone()]
    };
    let mut candidates = Vec::new();
    for project in projects {
        for child in project.sessions.snapshot() {
            let since = child.route_idle.lock().expect("route idle").since;
            candidates.push((since, project.clone(), child));
        }
    }
    candidates.sort_by_key(|(since, _, _)| *since);
    for (_, project, child) in candidates {
        if retire_idle(&project, &child, Instant::now(), true)? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn mount_route(
    parent: &Arc<ServeShared>,
    app: crate::TrustedProjectApplication,
) -> Result<Value, RpcError> {
    let bound_session_id = app.bound_session_id().map(str::to_owned);
    let mut child = ServeShared::new(Arc::new(Mutex::new(app)), parent.token.clone(), parent.port);
    let token = uuid::Uuid::new_v4().to_string();
    child.session_route = Some(token.clone());
    child.bound_session_id = bound_session_id;
    child.queue_frames = parent.queue_frames;
    child.host = Mutex::new(parent.host.lock().expect("host").clone());
    child.notification_scope =
        Mutex::new(parent.notification_scope.lock().expect("workspace").clone());
    let child = Arc::new(child);
    let mut entries = parent.sessions.entries.lock().expect("session routes");
    if parent.is_shutting_down() {
        drop(entries);
        child.mark_shutting_down();
        close_route(&child)?;
        return Err(RpcError::busy("host stopping"));
    }
    entries.insert(token, child.clone());
    drop(entries);
    child.spawn_notice_forwarder();
    Ok(describe(&child))
}

fn close_route(child: &ServeShared) -> Result<(), RpcError> {
    child.drain_workers();
    child
        .app
        .lock()
        .expect("session")
        .close_explicit()
        .map_err(protocol::app_error)
}

fn describe(shared: &ServeShared) -> Value {
    // Admission can own Application for the duration of tool setup. Still
    // expose its cancellation target to a concurrent route-list refresh.
    let active = shared.active_run_info();
    let starting = active["turn_target"]
        .as_str()
        .is_some_and(|t| t.ends_with(":0"));
    let app = if starting {
        shared.app.try_lock().ok()
    } else {
        Some(shared.app.lock().expect("session"))
    };
    let id = app
        .as_ref()
        .and_then(|a| a.current_session_id())
        .map(|id| id.to_string());
    let seq = app.as_ref().map(|app| app.committed_seq());
    drop(app);
    let approvals = !shared.pending.lock().expect("approval").is_empty();
    let questions = !shared.questions.0.lock().expect("question").is_empty();
    let workspace = shared.notification_scope.lock().expect("workspace").clone();
    let route = shared.session_route.as_deref().expect("scoped session");
    json!({
        "route_id":route,"api_prefix":format!("/workspace/{workspace}/session/{route}"),
        "session_id":id,"bound_id":shared.bound_session_id,
        "project_only_plugins":crate::application::PROJECT_ONLY,
        "last_seq":seq,
        "active_run":active,
        "approval_pending":approvals,
        "question_pending":questions
    })
}

pub(super) fn managed(
    method: &str,
    params: &Value,
    parent: &Arc<ServeShared>,
) -> Result<Value, RpcError> {
    let object = params
        .as_object()
        .ok_or_else(|| RpcError::bad_request("invalid params"))?;
    if method == "session.worktree_boundary" {
        let id = crate::SessionId::new(protocol::required_str(object, "id")?);
        let boundary = parent.app.lock().expect("source").managed_boundary(&id)?;
        return Ok(json!({"boundary":boundary}));
    }
    let operation = protocol::required_str(object, "operationId")?;
    let task = parent
        .app
        .lock()
        .expect("source")
        .managed_task(&operation, false)?;
    let cwd = std::path::Path::new(
        task["cwd"]
            .as_str()
            .ok_or_else(|| RpcError::bad_request("invalid task"))?,
    );
    let host = parent
        .host
        .lock()
        .expect("host")
        .upgrade()
        .ok_or_else(|| RpcError::busy("host stopping"))?;
    let target = host
        .route_for_root(cwd)
        .ok_or_else(|| RpcError::not_found("mount worktree first"))?;
    let _permit = target
        .try_connection_permit()
        .ok_or_else(|| RpcError::busy("workspace busy"))?;
    if target.app.lock().expect("target").project().root() != cwd || target.is_shutting_down() {
        return Err(RpcError::busy("worktree changed"));
    }
    if method == "session.handoff" {
        return handoff(parent, &target, params);
    }
    start_managed(parent, &target, params, operation, task)
}

fn start_managed(
    parent: &Arc<ServeShared>,
    target: &Arc<ServeShared>,
    params: &Value,
    operation: String,
    task: Value,
) -> Result<Value, RpcError> {
    if let Some(prompt) = params.get("prompt")
        && prompt["clientMessageId"] != task["clientMessageId"]
    {
        return Err(RpcError::bad_request("task changed"));
    }
    if parent
        .app
        .lock()
        .expect("source")
        .managed_task(&operation, true)?
        != task
    {
        return Err(RpcError::busy("worktree changed"));
    }
    let id = crate::SessionId::new(
        task["child"]
            .as_str()
            .ok_or_else(|| RpcError::bad_request("invalid task"))?
            .to_owned(),
    );
    let mut view = mount_or_release("session.open", params, target, Some(id))?;
    if task["automatic"] == true {
        let route = target
            .sessions
            .resolve(view["route_id"].as_str().expect("route"))?;
        route
            .automatic_copy
            .store(true, std::sync::atomic::Ordering::Release);
    }
    if let Some(prompt) = params.get("prompt") {
        let route = target
            .sessions
            .resolve(view["route_id"].as_str().expect("route"))?;
        if parent
            .app
            .lock()
            .expect("source")
            .managed_task(&operation, false)?
            != task
        {
            return Err(RpcError::bad_request("task changed"));
        }
        view["admission"] = protocol::dispatch("prompt.send", prompt, &route)?;
    }
    view["task"] = task;
    Ok(view)
}

fn handoff(local: &ServeShared, task: &ServeShared, params: &Value) -> Result<Value, RpcError> {
    let busy = || {
        RpcError::busy("worktree in use")
            .with_presentation(crate::i18n::UiMessage::new("worktree.handoff_busy"))
    };
    // Same project order as WorkspaceHost::stop_when_idle. A scheduler
    // tick may be waiting to read Application after the Git verification.
    // Let it finish before testing actual activity on both sides.
    if std::ptr::eq(local, task) {
        return Err(busy());
    }
    let mut pair = [local, task];
    pair.sort_by_key(|route| route.notification_scope.lock().expect("workspace").clone());
    let _roots = pair.map(|route| route.rpc_mutations.lock().expect("project mutation"));
    let children = pair
        .iter()
        .flat_map(|route| route.sessions.snapshot())
        .collect::<Vec<_>>();
    let _children = children
        .iter()
        .map(|child| child.rpc_mutations.lock().expect("child mutation"))
        .collect::<Vec<_>>();
    if !local.is_idle_for_takeover()
        || !task.is_idle_for_takeover()
        || local.is_shutting_down()
        || task.is_shutting_down()
    {
        return Err(busy());
    }
    let [first, second] = pair.map(|route| route.app.lock().expect("project application"));
    let (a, b) = if std::ptr::eq(pair[0], local) {
        (&first, &second)
    } else {
        (&second, &first)
    };
    a.handoff(b, params).map_err(protocol::app_error)
}
