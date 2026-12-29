//! Authenticated project routing. Each project has its own run, drafts,
//! approval arbitration and subscriber stream; the root control plane is shared.
use super::protocol::RpcError;
use super::state::ServeShared;
use crate::application::HostApplication;
use crate::{Project, ProjectAuthorization, TrustedProjectApplication};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_MOUNTED_PROJECTS: usize = 16;
mod directory;
#[cfg(test)]
mod lifecycle_tests;
mod organization;
mod reclaim;
pub(crate) const HOST_METHODS: &[&str] = &[
    "mcp.manage.list",
    "mcp.manage.get",
    "mcp.manage.save",
    "mcp.manage.remove",
    "mcp.manage.test",
    "plugin.list",
    "plugin.builtin.get",
    "plugin.builtin.preview",
    "plugin.builtin.set",
    "plugin.market",
    "plugin.prepare",
    "plugin.commit",
    "plugin.cancel",
    "plugin.remove",
    "host.describe",
    "host.focus",
    "host.focus.status",
    "host.runtime_status",
    "host.account_allowances",
    "host.stop",
    "host.restart_idle",
    "host.takeover",
    "workspace.list",
    "workspace.directory",
    "workspace.session_preview",
    "workspace.session_activity",
    "workspace.update",
    "workspace.reorder",
    "terminal.directory",
    "task.directory",
    "workspace.open",
];

struct Projects {
    application: HostApplication,
    routes: BTreeMap<String, Arc<ServeShared>>,
}

struct ManagedPath<'a>(&'a WorkspaceHost, &'a Path);
impl Drop for ManagedPath<'_> {
    fn drop(&mut self) {
        self.0
            .managed_paths
            .lock()
            .expect("managed paths")
            .remove(self.1);
    }
}

pub(crate) struct WorkspaceHost {
    projects: Mutex<Projects>,
    session_reader: crate::application::WorkspaceSessionReader,
    default_root: std::path::PathBuf,
    managed_paths: Mutex<std::collections::HashSet<std::path::PathBuf>>,
    instance: String,
    description: Value,
    shutdown: Arc<AtomicBool>,
    allowance_request: Mutex<()>,
    _runtime_lease: Mutex<Option<std::fs::File>>,
    pub(super) notifications: super::notifications::Notifications,
    pub(super) attention: super::attention::FrontendAttention,
    pub(super) computer_use: Arc<crate::native_tools::ui_activity::Activity>,
}

impl Drop for WorkspaceHost {
    fn drop(&mut self) {
        // Includes startup failures before the accept loop takes ownership.
        let _ = self.close();
    }
}

impl WorkspaceHost {
    fn startup_description(&self) -> Result<Value, RpcError> {
        if self.shutdown.load(Ordering::SeqCst) {
            return Err(RpcError::busy("host is shutting down"));
        }
        Ok(self.description.clone())
    }
    pub(super) fn is_stopping(&self) -> bool {
        self.shutdown.load(Ordering::Acquire)
    }
    pub(crate) fn shutdown_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.shutdown)
    }
    pub(super) fn mounted_routes(&self) -> Vec<Arc<ServeShared>> {
        self.projects
            .lock()
            .expect("host projects")
            .routes
            .values()
            .cloned()
            .collect()
    }

    pub(super) fn pending_notifications(&self) -> Vec<crate::host_client::HostNotification> {
        self.projects
            .lock()
            .expect("host projects")
            .routes
            .values()
            .flat_map(|s| std::iter::once(s.clone()).chain(s.sessions.snapshot()))
            .flat_map(|shared| shared.pending_notifications())
            .collect()
    }

    pub(crate) fn pin_runtime(&self) -> Result<(), String> {
        *self
            ._runtime_lease
            .lock()
            .map_err(|_| "runtime lease lock poisoned")? =
            crate::host_client::backend::hold_current_runtime()?;
        Ok(())
    }

    pub(crate) fn publish_endpoint(&self, root: &Path, port: u16) -> Result<(), String> {
        crate::host_client::discovery::publish(root, port, &self.instance)
    }
    pub(crate) fn matches_instance(&self, expected: &str) -> bool {
        self.instance == expected
    }
    pub(crate) fn new(
        application: TrustedProjectApplication,
        token: String,
        port: u16,
        queue_frames: usize,
        build_fingerprint: String,
        shutdown: Arc<AtomicBool>,
    ) -> Arc<Self> {
        let project = application.project().clone();
        let session_reader = application.workspace_session_reader();
        let availability = application.builtin_availability();
        let mut application = HostApplication::new(application);
        let instance = application.instance_id().to_owned();
        let description = json!({"protocol_version": 1, "instance_id": instance,
            "storage_root": application.storage_root(), "methods": HOST_METHODS,
            "wire_version": crate::wire::WIRE_VERSION,
            "journal_version": crate::session::compat::SESSION_FORMAT_VERSION,
            "product_version": crate::host_client::build_identity::product_version(),
            "build_fingerprint": build_fingerprint,
            "build_kind": if crate::host_client::build_identity::official_release() {"official"} else {"development"},
            "native_client_compatibility": 1,
            "capabilities": ["desktop-workbench-v1", "host.runtime_status", "computer-use-activity-v1","session-routes-v1","managed-worktrees-v1","automatic-worktrees-v1","linked-handoff-v1"],
            "builtin_availability": availability});
        let app = application
            .attach(project)
            .expect("bootstrap project is mounted");
        let mut shared = ServeShared::new(app, token, port);
        shared.queue_frames = queue_frames;
        let shared = Arc::new(shared);
        let computer_use = application.computer_use_activity();
        let host = Arc::new(Self {
            session_reader,
            default_root: shared
                .notification_root
                .canonicalize()
                .unwrap_or_else(|_| shared.notification_root.clone()),
            managed_paths: Default::default(),
            projects: Mutex::new(Projects {
                application,
                routes: BTreeMap::from([("default".into(), shared.clone())]),
            }),
            instance,
            description,
            _runtime_lease: Mutex::new(None),
            notifications: Default::default(),
            attention: Default::default(),
            computer_use,
            shutdown,
            allowance_request: Mutex::new(()),
        });
        *shared.host.lock().expect("host link") = Arc::downgrade(&host);
        host.restore_automatic_projects();
        shared.spawn_notice_forwarder();
        shared.spawn_automatic();
        shared.spawn_acp_continuation();
        host
    }

    fn restore_automatic_projects(self: &Arc<Self>) {
        let mut projects = self.projects.lock().expect("host projects");
        let default = projects
            .routes
            .get("default")
            .expect("default route")
            .clone();
        let roots = {
            let app = default.app.lock().expect("application lock");
            app.automatic_projects().and_then(|mut roots| {
                roots.extend(app.acp_pending_projects()?);
                roots.sort();
                roots.dedup();
                Ok(roots)
            })
        };
        match roots {
            Ok(roots) => {
                for root in roots {
                    if let Err(error) = self.open(
                        &mut projects,
                        serde_json::json!({"root":root}).as_object().unwrap(),
                    ) {
                        default.automatic_notice(
                            "error",
                            None,
                            Some(
                                crate::i18n::UiMessage::new("schedule.project_unavailable")
                                    .arg("detail", error.message),
                            ),
                        );
                    }
                }
            }
            Err(error) => default.automatic_notice("error", None, Some(error.presentation())),
        }
    }

    pub(crate) fn route(&self, id: &str) -> Result<Arc<ServeShared>, RpcError> {
        self.projects
            .lock()
            .expect("host projects")
            .routes
            .get(id)
            .map(|shared| {
                shared.touch();
                shared.clone()
            })
            .ok_or_else(|| RpcError::not_found("workspace is not mounted"))
    }

    /// 列出全部已显式信任且目录存在的工作区 `(project_id, root, display_name)`，绝不暴露未授权目录。
    pub(crate) fn trusted_workspace_entries(&self) -> Vec<(String, std::path::PathBuf, String)> {
        let projects = self.projects.lock().expect("host projects");
        let mut entries = Vec::new();
        let mut seen_roots = std::collections::HashSet::new();
        let mut used_ids = std::collections::HashSet::new();

        if let Some(default) = projects.routes.get("default") {
            let (root, title) = route_root_and_title(default);
            let canon = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
            seen_roots.insert(canon);
            used_ids.insert("default".to_owned());
            entries.push(("default".to_owned(), root, title));
        }

        for (id, shared) in &projects.routes {
            if id == "default" {
                continue;
            }
            let (root, title) = route_root_and_title(shared);
            let canon = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
            if seen_roots.insert(canon) {
                let pid = unique_virtual_project_id(&title, Some(id), &mut used_ids);
                entries.push((pid, root, title));
            }
        }

        for item in projects.application.workspace_directory() {
            let root = std::path::PathBuf::from(&item.root);
            if !root.is_dir()
                || !projects
                    .application
                    .is_project_trusted(&Project::new(&root))
            {
                continue;
            }
            let canon = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
            if seen_roots.insert(canon) {
                let title = if item.title.trim().is_empty() {
                    path_display_name(&root)
                } else {
                    item.title.clone()
                };
                let pid =
                    unique_virtual_project_id(&title, item.project_id.as_deref(), &mut used_ids);
                entries.push((pid, root, title));
            }
        }
        entries
    }

    /// 按宿主机目录匹配或按需懒挂载已显式信任的工作区（严格 `trust: false`，拒绝未授权目录）。
    pub(crate) fn open_trusted_root(
        self: &Arc<Self>,
        target: &Path,
    ) -> Result<Arc<ServeShared>, String> {
        if let Some(existing) = self.route_for_root(target) {
            return Ok(existing);
        }
        let Some(root_str) = target.to_str() else {
            return Err("workspace path is not valid UTF-8".to_owned());
        };
        let mut projects = self.projects.lock().expect("host projects");
        let params = json!({ "root": root_str, "trust": false });
        let opened = self
            .open(&mut projects, params.as_object().expect("json object"))
            .map_err(|error| error.message)?;
        let id = opened
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| "opened workspace missing id".to_owned())?;
        projects
            .routes
            .get(id)
            .cloned()
            .ok_or_else(|| "opened workspace route missing".to_owned())
    }

    /// 按宿主机目录精确匹配已挂载工作区（拒绝任何未授权越界路径）。
    pub(crate) fn route_for_root(&self, target: &Path) -> Option<Arc<ServeShared>> {
        let canonical_target =
            std::fs::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
        let projects = self.projects.lock().expect("host projects");
        for shared in projects.routes.values() {
            let root = shared
                .app
                .lock()
                .expect("application lock")
                .project()
                .root()
                .to_path_buf();
            let canonical_root = std::fs::canonicalize(&root).unwrap_or(root);
            if canonical_root == canonical_target {
                shared.touch();
                return Some(Arc::clone(shared));
            }
        }
        None
    }

    fn session_preview(&self, params: &Value) -> Result<Value, RpcError> {
        let unavailable = || RpcError::not_found("project session preview unavailable");
        let project = params["projectId"].as_str().ok_or_else(unavailable)?;
        if let Some(id) = params.get("sessionId") {
            let id = id.as_str().ok_or_else(unavailable)?;
            let detail = self
                .session_reader
                .detail(project, id)
                .ok_or_else(unavailable)?;
            return Ok(json!(detail));
        }
        let sessions = self
            .session_reader
            .preview(project)
            .ok_or_else(unavailable)?;
        Ok(
            json!({"sessions":sessions.iter().map(super::shapes::session_summary_json).collect::<Vec<_>>()}),
        )
    }

    pub(crate) fn dispatch(
        self: &Arc<Self>,
        method: &str,
        params: &Value,
    ) -> Result<Value, RpcError> {
        if method == "workspace.session_preview" {
            return self.session_preview(params);
        }
        if method == "workspace.session_activity" {
            return Ok(self.session_activity());
        }
        if method == "terminal.directory" {
            return self.terminal_directory();
        }
        if matches!(method, "host.focus" | "host.focus.status") {
            return self.attention.dispatch(method, params);
        }
        if method == "task.directory" {
            let reader = self
                .projects
                .lock()
                .expect("host projects")
                .application
                .task_directory_reader();
            let value = reader.read().map_err(super::protocol::app_error)?;
            return serde_json::to_value(value).map_err(|e| RpcError::internal(e.to_string()));
        }
        if let Some(value) = self.workspace_edit(method, params)? {
            return Ok(value);
        }
        if method == "host.account_allowances" {
            return self.account_allowances(params);
        }
        let params = params
            .as_object()
            .ok_or_else(|| RpcError::bad_request("params must be an object"))?;
        if method == "host.stop" {
            self.shutdown.store(true, Ordering::SeqCst);
            return Ok(json!({"stopping": true}));
        }
        if method == "host.takeover" {
            return self.takeover(params);
        }
        if method == "host.restart_idle" {
            self.check_shutdown_instance(params)?;
            let busy = if params.get("for_exit").and_then(Value::as_bool) == Some(true) {
                ServeShared::has_running_work
            } else {
                |shared: &ServeShared| !shared.is_idle_for_takeover()
            };
            return self.stop_when_idle(busy);
        }
        if method == "host.describe" {
            return self.startup_description();
        }
        let mut projects = self.projects.lock().expect("host projects");
        if self.shutdown.load(Ordering::SeqCst) {
            return Err(RpcError::busy("host is shutting down"));
        }
        if method.starts_with("mcp.manage.") {
            return super::mcp_settings::dispatch(&mut projects.application, method, params);
        }
        if method.starts_with("plugin.") {
            return super::plugins::dispatch(&mut projects.application, method, params);
        }
        match method {
            "host.runtime_status" => {
                let busy = projects
                    .routes
                    .iter()
                    .filter(|(_, shared)| !shared.is_idle_for_takeover())
                    .map(|(id, _)| id)
                    .collect::<Vec<_>>();
                let running = projects
                    .routes
                    .iter()
                    .filter(|(_, shared)| shared.has_running_work())
                    .map(|(id, _)| id)
                    .collect::<Vec<_>>();
                let activity = projects
                    .routes
                    .iter()
                    .filter(|(_, shared)| !shared.is_idle_for_takeover())
                    .map(|(_, shared)| shared.quit_facts())
                    .collect::<Vec<_>>();
                Ok(json!({"instance_id": self.instance,
                    "product_version": crate::host_client::build_identity::product_version(),
                    "ready": busy.is_empty(), "busy_workspaces": busy,
                    "running_workspaces": running, "activity": activity}))
            }
            "workspace.list" => Ok(
                json!({"workspaces": projects.routes.iter().map(|(id, shared)| {
                let app = shared.app.lock().expect("application lock");
                json!({"id": id, "root": app.project().root(), "api_prefix": format!("/workspace/{id}")})
            }).collect::<Vec<_>>()}),
            ),
            "workspace.directory" => Ok(directory::read(&projects)),
            "workspace.open" => self.open(&mut projects, params),
            _ => Err(RpcError::bad_request("unknown host method")),
        }
    }

    fn account_allowances(&self, params: &Value) -> Result<Value, RpcError> {
        if !params.as_object().is_some_and(|params| params.is_empty()) {
            return Err(RpcError::bad_request("allowance query accepts no fields"));
        }
        if self.is_stopping() {
            return Err(RpcError::busy("host is shutting down"));
        }
        let _request = self
            .allowance_request
            .try_lock()
            .map_err(|_| RpcError::busy("allowance refresh in progress"))?;
        let reader = self
            .route("default")?
            .app
            .lock()
            .expect("application lock")
            .account_allowances()
            .map_err(super::protocol::app_error)?;
        serde_json::to_value(reader.refresh())
            .map_err(|error| RpcError::internal(error.to_string()))
    }

    fn check_shutdown_instance(
        &self,
        params: &serde_json::Map<String, Value>,
    ) -> Result<(), RpcError> {
        let expected = params
            .get("expected_instance_id")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::bad_request("expected_instance_id is required"))?;
        if expected != self.instance {
            return Err(RpcError::busy(
                "host instance changed; refresh before requesting shutdown",
            ));
        }
        Ok(())
    }

    fn takeover(&self, params: &serde_json::Map<String, Value>) -> Result<Value, RpcError> {
        self.check_shutdown_instance(params)?;
        let replacement = params
            .get("replacement_product_version")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::bad_request("replacement_product_version is required"))?;
        let order = crate::host_client::build_identity::compare_product_versions(
            replacement,
            crate::host_client::build_identity::product_version(),
        )
        .map_err(|_| RpcError::bad_request("replacement_product_version is invalid"))?;
        if order != std::cmp::Ordering::Greater {
            return Err(RpcError::bad_request(
                "replacement_product_version must be newer than the running host",
            ));
        }

        self.stop_when_idle(|shared| !shared.is_idle_for_takeover())
    }

    fn stop_when_idle(&self, busy: fn(&ServeShared) -> bool) -> Result<Value, RpcError> {
        let projects = self.projects.lock().expect("host projects");
        if self.shutdown.load(Ordering::SeqCst) {
            return Ok(json!({"stopping": true}));
        }
        let routes = projects.routes.values().cloned().collect::<Vec<_>>();
        let _mutations = routes
            .iter()
            .map(|shared| shared.rpc_mutations.lock().expect("project RPC mutation"))
            .collect::<Vec<_>>();
        let children = routes
            .iter()
            .flat_map(|s| s.sessions.snapshot())
            .collect::<Vec<_>>();
        let _child_mutations = children
            .iter()
            .map(|s| s.rpc_mutations.lock().expect("session mutation"))
            .collect::<Vec<_>>();
        if routes.iter().any(|shared| busy(shared)) {
            return Err(RpcError::busy(
                "host has active work; finish or cancel it before restarting",
            ));
        }
        for shared in routes.iter().chain(&children) {
            shared.mark_shutting_down();
        }
        self.shutdown.store(true, Ordering::SeqCst);
        Ok(json!({"stopping": true}))
    }

    // Retaining a directory must not permanently occupy a Host mount.
    // Detach only an idle automatic route, through normal connection checks.
    fn make_copy_room(&self) {
        let mut targets = {
            let projects = self.projects.lock().expect("host projects");
            if projects.routes.len() < MAX_MOUNTED_PROJECTS
                || projects
                    .routes
                    .iter()
                    .any(|(id, r)| id != "default" && r.is_idle_for_reclaim())
            {
                return;
            }
            projects
                .routes
                .iter()
                .filter(|(id, _)| id.as_str() != "default")
                .map(|(_, route)| route.clone())
                .collect::<Vec<_>>()
        };
        targets.sort_by_key(|r| r.last_access());
        for target in targets {
            if Self::release_idle_copy(&target) {
                break;
            }
        }
    }

    fn release_idle_copy(target: &Arc<ServeShared>) -> bool {
        let children = target.sessions.snapshot();
        let [child] = children.as_slice() else {
            return false;
        };
        if !child.automatic_copy.load(Ordering::Acquire)
            || target.has_connections()
            || !target.is_idle_for_takeover()
            || child
                .app
                .lock()
                .expect("copy")
                .current_session_id()
                .is_none()
        {
            return false;
        }
        super::session_routes::dispatch(
            "session.release",
            &json!({"route_id":child.session_route}),
            target,
        )
        .is_ok()
    }

    pub(super) fn open_copy(self: &Arc<Self>, task: &Value) -> Result<Value, RpcError> {
        self.make_copy_room();
        let mut projects = self.projects.lock().expect("host projects");
        let path = Path::new(
            task["cwd"]
                .as_str()
                .ok_or_else(|| RpcError::bad_request("invalid task"))?,
        );
        if path.canonicalize().ok().as_deref() != Some(path)
            || crate::development::check_managed_target(projects.application.storage_root(), path)
                != Ok(true)
        {
            return Err(worktree_mounted("worktree changed"));
        }
        let args = json!({"root":path,"trust":task["fresh"]==true});
        self.open(&mut projects, args.as_object().expect("copy params"))
    }

    fn open(
        self: &Arc<Self>,
        projects: &mut Projects,
        params: &serde_json::Map<String, Value>,
    ) -> Result<Value, RpcError> {
        let path = params
            .get("root")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::bad_request("root is required"))?;
        let path = std::path::Path::new(path);
        if !path.is_absolute() {
            return Err(RpcError::bad_request("root must be absolute"));
        }
        let root = path
            .canonicalize()
            .map_err(|_| RpcError::not_found("project directory is unavailable"))?;
        if self
            .managed_paths
            .lock()
            .expect("managed paths")
            .iter()
            .any(|path| root.starts_with(path))
        {
            return Err(worktree_mounted("worktree operation in progress"));
        }
        for (id, shared) in &projects.routes {
            if shared
                .app
                .lock()
                .expect("application lock")
                .project()
                .root()
                .canonicalize()
                .ok()
                .as_ref()
                == Some(&root)
            {
                projects
                    .application
                    .restore_workspace_listing(&root)
                    .map_err(|error| RpcError::bad_request(error.to_string()))?;
                shared.touch();
                return Ok(json!({"id": id, "api_prefix": format!("/workspace/{id}")}));
            }
        }
        // A transport credential alone is not project trust. Consent is explicit.
        let authorize = match params.get("trust") {
            None | Some(Value::Bool(false)) => false,
            Some(Value::Bool(true)) => true,
            _ => return Err(RpcError::bad_request("trust must be a boolean")),
        };
        if !root.is_dir() {
            let message = crate::i18n::UiMessage::new("host.project_unavailable");
            return Err(
                RpcError::bad_request("project must be a directory").with_presentation(message)
            );
        }
        if !authorize
            && !projects
                .application
                .is_project_trusted(&Project::new(&root))
        {
            let message = crate::i18n::UiMessage::new("host.project_untrusted");
            return Err(RpcError::bad_request(message.english()).with_presentation(message));
        }
        if projects.routes.len() >= MAX_MOUNTED_PROJECTS {
            self.reclaim_one(projects)?;
        }
        let initial_session = match params.get("session") {
            None => None,
            Some(Value::String(id)) if !id.is_empty() => Some(crate::SessionId::new(id.clone())),
            _ => return Err(RpcError::bad_request("session must be a nonempty string")),
        };
        let app = if let Some(session) = initial_session {
            projects
                .application
                .attach_for_session(Project::new(root), session)
        } else if authorize {
            projects
                .application
                .authorize_and_attach(Project::new(root), ProjectAuthorization::grant())
        } else {
            projects.application.attach(Project::new(root))
        }
        .map_err(|error| RpcError::bad_request(error.to_string()))?;
        projects
            .application
            .restore_workspace_listing(app.lock().expect("application lock").project().root())
            .map_err(|error| RpcError::bad_request(error.to_string()))?;
        let shared = self.shared_for(projects, app);
        let id = uuid::Uuid::new_v4().to_string();
        *shared
            .notification_scope
            .lock()
            .expect("notification scope") = id.clone();
        projects.routes.insert(id.clone(), shared);
        Ok(json!({"id": id, "api_prefix": format!("/workspace/{id}")}))
    }

    fn shared_for(
        self: &Arc<Self>,
        projects: &Projects,
        app: Arc<Mutex<TrustedProjectApplication>>,
    ) -> Arc<ServeShared> {
        let default = projects.routes.get("default").expect("default route");
        let mut shared = ServeShared::new(app, default.token.clone(), default.port);
        shared.queue_frames = default.queue_frames;
        let shared = Arc::new(shared);
        *shared.host.lock().expect("host link") = Arc::downgrade(self);
        shared.spawn_notice_forwarder();
        shared.spawn_automatic();
        shared.spawn_acp_continuation();
        shared
    }

    pub(super) fn annotate_worktrees(&self, result: &mut Value) {
        let Some(rows) = result["trees"].as_array_mut() else {
            return;
        };
        let routes = self.projects.lock().expect("host projects").routes.clone();
        for row in rows {
            let Some(path) = row["path"].as_str().map(Path::new) else {
                continue;
            };
            if row["removed"] == true {
                continue;
            }
            let mut active = false;
            let mut mounted = None;
            for (id, route) in &routes {
                let root = self.mounted_root(id, route);
                if root.starts_with(path) {
                    active |= route.has_running_work();
                    if row["task"]["cwd"] == json!(root) {
                        mounted = Some(id);
                    }
                }
            }
            row["running"] = json!(active);
            if let Some(id) = mounted {
                row["workspaceId"] = json!(id);
            }
        }
    }

    fn mounted_root<'a>(&'a self, id: &str, route: &'a ServeShared) -> &'a Path {
        // Non-default mounts have already passed through open's canonicalization.
        if id == "default" {
            self.default_root.as_path()
        } else {
            route.notification_root.as_path()
        }
    }

    pub(super) fn annotate_review(&self, view: &mut Value) {
        let Some(cwd) = view["cwd"].as_str() else {
            return;
        };
        if let Some(shared) = self.route_for_root(Path::new(cwd)) {
            view["workspaceId"] =
                json!(shared.notification_scope.lock().expect("workspace").clone());
            view["attached"] = json!(
                shared
                    .sessions
                    .snapshot()
                    .iter()
                    .filter_map(|s| s.session_route.clone())
                    .collect::<Vec<_>>()
            );
        }
    }

    // Only reserve the tree while holding the global table lock. In particular,
    // never take the repository lane or run Git under this lock.
    fn managed_mount(
        self: &Arc<Self>,
        path: &Path,
        cwd: &Path,
        cleanup: bool,
    ) -> Result<Option<Arc<ServeShared>>, RpcError> {
        let deadline = Instant::now() + Duration::from_secs(2);
        let busy = || worktree_mounted("worktree project is in use");
        loop {
            let mut projects = self.projects.lock().expect("host projects");
            let mut mounted = None;
            for (id, route) in &projects.routes {
                let root = self.mounted_root(id, route);
                if root.starts_with(path) {
                    if root != cwd || mounted.is_some() {
                        return Err(busy());
                    }
                    mounted = Some(id.clone());
                }
            }
            let Some(id) = mounted else { return Ok(None) };
            if !cleanup {
                return Ok(Some(projects.routes[&id].clone()));
            }
            if id == "default" || !projects.routes[&id].is_idle_for_reclaim() {
                return Err(busy());
            }
            if self.reclaim_route(&mut projects, &id)? {
                return Ok(None);
            }
            drop(projects);
            if Instant::now() >= deadline {
                return Err(busy());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub(super) fn with_managed_result(
        self: &Arc<Self>,
        source: &Arc<ServeShared>,
        view: &Value,
        apply: impl FnOnce() -> Result<Value, RpcError>,
    ) -> Result<Value, RpcError> {
        let busy = || worktree_mounted("worktree project is in use");
        let path = Path::new(view["path"].as_str().ok_or_else(busy)?);
        let cwd = Path::new(view["cwd"].as_str().ok_or_else(busy)?);
        {
            let mut paths = self.managed_paths.lock().expect("managed paths");
            if paths
                .iter()
                .any(|other| other.starts_with(path) || path.starts_with(other))
            {
                return Err(busy());
            }
            paths.insert(path.to_owned());
        }
        let _reservation = ManagedPath(self, path);
        if source.is_shutting_down() || !source.is_idle_for_takeover() {
            return Err(busy());
        }
        let target = self.managed_mount(path, cwd, view["action"] == "cleanup")?;
        let mut roots = vec![source];
        if let Some(route) = &target {
            roots.push(route);
        }
        roots.sort_by_key(|s| s.notification_scope.lock().expect("workspace").clone());
        let _roots = roots
            .iter()
            .map(|s| s.rpc_mutations.try_lock().map_err(|_| busy()))
            .collect::<Result<Vec<_>, _>>()?;
        let children = roots
            .iter()
            .flat_map(|s| s.sessions.snapshot())
            .collect::<Vec<_>>();
        let _children = children
            .iter()
            .map(|s| s.rpc_mutations.try_lock().map_err(|_| busy()))
            .collect::<Result<Vec<_>, _>>()?;
        let mut guards = vec![];
        for route in roots.iter() {
            if route.is_shutting_down() || !route.is_idle_for_takeover() {
                return Err(busy());
            }
            guards.push(
                route
                    .app
                    .try_lock()
                    .map_err(|_| busy())?
                    .managed_maintenance()
                    .map_err(|_| busy())?,
            );
        }
        apply()
    }

    pub(super) fn with_worktree_removal(
        self: &Arc<Self>,
        path: &Path,
        validate: impl FnOnce() -> Result<(), RpcError>,
        remove: impl FnOnce() -> Result<Value, RpcError>,
    ) -> Result<Value, RpcError> {
        // workspace.open takes this same lock. It cannot mount the directory
        // between the activity check and the Git removal.
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut validate = Some(validate);
        loop {
            let mut projects = self.projects.lock().expect("host projects");
            let Some((id, exact)) = mounted_worktree_route(&projects, path) else {
                return remove();
            };
            if let Some(validate) = validate.take() {
                validate()?;
            }
            if !exact {
                return Err(worktree_mounted("worktree project is mounted"));
            }
            if self.reclaim_route(&mut projects, &id)? {
                if nested_worktree_route(&projects, path) {
                    return Err(worktree_mounted("a nested worktree project is mounted"));
                }
                return remove();
            }
            let idle = projects
                .routes
                .get(&id)
                .is_some_and(|shared| shared.is_idle_for_reclaim());
            drop(projects);
            if !idle || Instant::now() >= deadline {
                return Err(worktree_mounted("worktree project is mounted"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub(crate) fn close(&self) -> Result<(), String> {
        self.shutdown.store(true, Ordering::SeqCst);
        let routes = self
            .projects
            .lock()
            .expect("host projects")
            .routes
            .values()
            .cloned()
            .collect::<Vec<_>>();
        for shared in &routes {
            shared.mark_shutting_down();
            shared.sessions.wait_for_mount();
            shared.app.lock().expect("application lock").close_acp();
        }
        let children = routes
            .iter()
            .flat_map(|s| s.sessions.take_all())
            .collect::<Vec<_>>();
        for shared in children.iter().chain(&routes) {
            if shared.session_route.is_some() {
                shared.mark_shutting_down();
            }
            shared.cancel_active_run();
            shared.clear_subscribers();
        }
        // 先排空全部连接线程（包括承载子路由 HTTP 的默认路由连接），再排空子/父 worker，防止迟到登记逃逸。
        for shared in routes.iter().chain(&children) {
            shared.drain_connections();
        }
        for shared in children.iter().chain(&routes) {
            shared.drain_workers();
        }
        let mut errors = Vec::new();
        for child in children {
            if let Err(error) = child.app.lock().expect("session").close_explicit() {
                errors.push(error.to_string());
            }
        }
        drop(routes);
        let close = {
            let mut projects = self.projects.lock().expect("host projects");
            projects.routes.clear();
            projects.application.take_for_close()
        };
        if let Err(error) = close.and_then(|close| close()) {
            errors.push(error.to_string());
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }
}

fn route_root_and_title(shared: &Arc<ServeShared>) -> (std::path::PathBuf, String) {
    let app = shared.app.lock().expect("application lock");
    let root = app.project().root().to_path_buf();
    let entry = app.workspace_directory_entry();
    let title = if entry.title.trim().is_empty() {
        path_display_name(&root)
    } else {
        entry.title
    };
    (root, title)
}

fn path_display_name(root: &Path) -> String {
    root.file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("workspace")
        .to_owned()
}

fn unique_virtual_project_id(
    title: &str,
    fallback_id: Option<&str>,
    used: &mut std::collections::HashSet<String>,
) -> String {
    let mut slug: String = title
        .chars()
        .filter_map(|ch| {
            if ch.is_ascii_alphanumeric() {
                Some(ch.to_ascii_lowercase())
            } else if matches!(ch, '-' | '_' | ' ') {
                Some('-')
            } else {
                None
            }
        })
        .collect();
    slug = slug.trim_matches('-').to_owned();
    let base = if !slug.is_empty() && atlink_core::validate_project_id(&slug).is_ok() {
        slug
    } else if let Some(fb) = fallback_id
        && atlink_core::validate_project_id(fb).is_ok()
    {
        fb.to_owned()
    } else {
        format!("proj-{}", used.len() + 1)
    };
    if used.insert(base.clone()) {
        return base;
    }
    let mut suffix = 2usize;
    loop {
        let candidate = format!("{base}-{suffix}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        suffix += 1;
    }
}

fn worktree_mounted(message: &str) -> RpcError {
    RpcError::busy(message).with_presentation(crate::i18n::UiMessage::new("worktree.mounted"))
}

fn mounted_worktree_route(projects: &Projects, path: &Path) -> Option<(String, bool)> {
    let canonical = path.canonicalize().ok();
    projects.routes.iter().find_map(|(id, shared)| {
        let app = shared.app.lock().expect("application lock");
        let root = app.project().root();
        canonical
            .as_deref()
            .filter(|path| root.starts_with(path))
            .map(|path| (id.clone(), root == path))
    })
}

fn nested_worktree_route(projects: &Projects, path: &Path) -> bool {
    let canonical = path.canonicalize().ok();
    projects.routes.values().any(|shared| {
        let app = shared.app.lock().expect("application lock");
        canonical
            .as_ref()
            .is_some_and(|path| app.project().root().starts_with(path))
    })
}
