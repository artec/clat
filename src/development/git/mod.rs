//! Human Git workflows. Operations survive client retries; unknown outcomes never replay.
use super::*;
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
mod actions;
mod backups;
mod command;
mod commit_workflow;
mod evidence;
mod history;
mod index;
mod model;
mod operations;
mod query;
mod reconcile;
mod recovery;
mod repositories;
mod settings;
mod staged;
mod worktree;
use settings::GitSettings;
pub(crate) use worktree::{check_managed_target, verify_linked_destination};
#[cfg(test)]
pub(super) fn test_repository_lock(project: &Project) -> Result<Arc<Mutex<()>>, String> {
    command::repo_lock(project)
}
pub use model::GitModel;
#[derive(Serialize, Deserialize, Clone)]
struct SavedOperation {
    signature: String,
    #[serde(default)]
    push_after_commit: bool,
    request: Value,
    view: OperationView,
}
#[derive(Default, Serialize, Deserialize)]
struct SavedOperations {
    rows: BTreeMap<String, SavedOperation>,
}
struct Operation {
    saved: Mutex<SavedOperation>,
    cancel: CancelToken,
}
pub(super) struct GitService {
    repositories: Mutex<BTreeMap<String, Arc<GitService>>>,
    project: Project,
    settings_write: Mutex<()>,
    store: store::Store,
    operations: Mutex<BTreeMap<String, Arc<Operation>>>,
    closed: AtomicBool,
    workers: Mutex<Vec<std::thread::JoinHandle<()>>>,
}
impl GitService {
    pub(super) fn new(project: Project, store: store::Store) -> Self {
        Self {
            repositories: Mutex::new(BTreeMap::new()),
            project,
            settings_write: Mutex::new(()),
            store,
            operations: Mutex::new(BTreeMap::new()),
            closed: AtomicBool::new(false),
            workers: Mutex::new(Vec::new()),
        }
    }
    pub(super) fn request(
        self: &Arc<Self>,
        method: &str,
        value: &Value,
        model: Option<GitModel>,
    ) -> Result<Value, String> {
        if method == "git.repositories" {
            return self.repositories();
        }
        if let Some(id) = value.get("repositoryId") {
            if method.starts_with("git.worktree.auto.")
                || matches!(
                    method,
                    "git.worktree.finish" | "git.worktree.review" | "git.worktree.preflight"
                )
                || value["intent"]["action"] == "managed"
                || value["action"] == "managed"
                || value["managed"] == true
            {
                return Err("path_denied".into());
            }
            let service = self.repository(id.as_str().ok_or("git_repository_missing")?)?;
            let mut scoped = value.clone();
            scoped
                .as_object_mut()
                .ok_or("invalid_request")?
                .remove("repositoryId");
            return service.request_local(method, &scoped, model, self);
        }
        self.request_local(method, value, model, self)
    }
    fn request_local(
        self: &Arc<Self>,
        method: &str,
        value: &Value,
        model: Option<GitModel>,
        settings_owner: &Self,
    ) -> Result<Value, String> {
        match method {
            m if m.starts_with("git.worktree.auto.") => self.worktree_request(method, value),
            "git.worktree.list"
            | "git.worktree.preview"
            | "git.worktree.apply"
            | "git.worktree.review"
            | "git.worktree.finish"
            | "git.worktree.preflight"
            | "git.worktree.operation" => self.worktree_request(method, value),
            "git.snapshot" => self.snapshot(),
            "git.backups" => self.backups(),
            "git.diff" => self.diff(value),
            "git.branches" => self.branches(),
            "git.history" => self.history(value),
            "git.commit.files" => self.commit_files(value),
            "git.commit.detail" => self.commit_detail(value),
            "git.settings" | "git.settings.set" => settings_owner.settings(method, value),
            "git.operation" => self.operation(value, false),
            "git.cancel" => self.operation(value, true),
            "git.start" => self.start(value.clone(), model, settings_owner),
            _ => Err("unknown_method".into()),
        }
    }
    pub(super) fn has_live_work(&self) -> bool {
        self.repositories
            .lock()
            .expect("repositories")
            .values()
            .any(|s| s.has_live_work())
            || self
                .operations
                .lock()
                .expect("git operations")
                .values()
                .any(|op| {
                    matches!(
                        op.saved.lock().expect("git operation").view.phase.as_str(),
                        "pending" | "running" | "generating" | "committing"
                    )
                })
    }
    pub(super) fn cancel_all(&self) -> Result<(), String> {
        self.closed.store(true, Ordering::SeqCst);
        let mut failed = false;
        for service in self.repositories.lock().expect("repositories").values() {
            failed |= service.cancel_all().is_err();
        }
        for op in self.operations.lock().expect("git operations").values() {
            op.cancel.cancel();
        }
        failed |= super::lifecycle::join(&self.workers).is_err();
        if failed {
            Err("cleanup_failed".into())
        } else {
            Ok(())
        }
    }
}
