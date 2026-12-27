//! Transport-only route decoration of the core's project directory.
use super::{Projects, Value, json};

pub(super) fn read(projects: &Projects) -> Value {
    let routes = projects
        .routes
        .iter()
        .map(|(id, shared)| {
            let app = shared.app.lock().expect("application lock");
            (app.workspace_directory_entry().root, id)
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    let entries = projects
        .application
        .workspace_directory()
        .into_iter()
        .map(|entry| {
            let route = routes.get(&entry.root);
            let prefix = route.map(|id| format!("/workspace/{id}"));
            let mut value = json!(entry);
            value["route_id"] = json!(route);
            value["api_prefix"] = json!(prefix);
            value
        })
        .collect::<Vec<_>>();
    json!({"projects":entries})
}

impl super::WorkspaceHost {
    // One bounded read for all mounted projects, without taking Application
    // locks, reading history, touching access times or subscribing to each run.
    pub(super) fn session_activity(&self) -> Value {
        let mut projects = serde_json::Map::new();
        for parent in self.mounted_routes() {
            let workspace = parent.notification_scope.lock().expect("workspace").clone();
            let mut rows = Vec::new();
            for view in std::iter::once(parent.clone()).chain(parent.sessions.snapshot()) {
                let active = {
                    let inner = view.inner.lock().expect("serve inner");
                    inner.active_run.as_ref().map(|run| run.session_id.clone())
                };
                if active.is_none() && view.session_route.is_none() {
                    continue;
                }
                let state = if active.is_none() {
                    "idle"
                } else if !view.pending.lock().expect("approvals").is_empty() {
                    "approval"
                } else if !view.questions.0.lock().expect("questions").is_empty() {
                    "question"
                } else {
                    "running"
                };
                rows.push(json!({"route_id":view.session_route, "session_id":active.flatten().or_else(||view.bound_session_id.clone()), "state":state}));
            }
            projects.insert(workspace, Value::Array(rows));
        }
        json!({"projects":projects})
    }

    pub(super) fn terminal_directory(&self) -> Result<Value, super::RpcError> {
        let (sources, routes) = {
            let projects = self.projects.lock().expect("host projects");
            let routes = projects
                .routes
                .iter()
                .map(|(id, shared)| {
                    (
                        shared
                            .app
                            .lock()
                            .expect("application")
                            .workspace_directory_entry()
                            .root,
                        id.clone(),
                    )
                })
                .collect::<std::collections::BTreeMap<_, _>>();
            (projects.application.terminal_directory_sources(), routes)
        };
        let rows = sources
            .into_iter()
            .map(|(project, service)| {
                let mut row = json!(project);
                row["route_id"] = json!(routes.get(&project.root));
                match service.read() {
                    Ok(value) => row["terminals"] = value["terminals"].clone(),
                    Err(error) => {
                        row["terminals"] = json!([]);
                        row["error"] = json!(error.raw);
                        row["presentation"] = json!(error.presentation);
                    }
                }
                row
            })
            .collect::<Vec<_>>();
        Ok(json!({"projects":rows}))
    }
}
