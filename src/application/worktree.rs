//! Application trust and project identity gates for worktree session lineage.
use super::*;
use crate::session::key::{ProjectKey, SessionKey};
use std::path::Path;

impl TrustedProjectApplication {
    pub fn worktree_handoff_busy(&self) -> bool {
        self.active_run
            .as_ref()
            .is_some_and(|run| !run.is_finished())
            || self
                .active_compaction
                .as_ref()
                .is_some_and(|run| !run.is_finished())
            || self.has_active_acp()
            || self.has_development_work()
            || self.has_utility_work()
            || self.has_background_jobs()
            || self.has_automatic_work()
            || self.draft_images.has_live_drafts()
    }

    pub fn fork_worktree_session(
        &self,
        source: &SessionId,
        child: &SessionId,
        destination: &Path,
    ) -> Result<(), ApplicationError> {
        self.fork_worktree_between(self.project().root(), source, destination, child)
    }

    /// Standalone TUI mounts the target after releasing the source runtime.
    /// Both project trust records are still checked by the same core path.
    pub fn fork_worktree_from(
        &mut self,
        source_root: &Path,
        source: &SessionId,
        child: &SessionId,
    ) -> Result<(), ApplicationError> {
        self.fork_worktree_between(source_root, source, self.project().root(), child)?;
        self.switch_session_tail(child.clone(), 0).map(|_| ())
    }

    fn fork_worktree_between(
        &self,
        source_root: &Path,
        source: &SessionId,
        target_root: &Path,
        child: &SessionId,
    ) -> Result<(), ApplicationError> {
        let invalid =
            || ApplicationError::presented(crate::i18n::UiMessage::new("worktree.fork_invalid"));
        if uuid::Uuid::parse_str(child.as_str()).is_err() {
            return Err(invalid());
        }
        let source_root = source_root.canonicalize().map_err(|_| invalid())?;
        let target_root = target_root.canonicalize().map_err(|_| invalid())?;
        if !self.control.is_project_trusted(&source_root)
            || !self.control.is_project_trusted(&target_root)
        {
            return Err(ApplicationError::presented(crate::i18n::UiMessage::new(
                "host.project_untrusted",
            )));
        }
        crate::development::verify_linked_destination(
            &Project::new(&source_root),
            &Project::new(&target_root),
        )
        .map_err(|_| invalid())?;
        let source = SessionKey {
            project: ProjectKey::from_cwd(source_root.to_str().ok_or_else(invalid)?),
            id: source.clone(),
        };
        let target = SessionKey {
            project: ProjectKey::from_cwd(target_root.to_str().ok_or_else(invalid)?),
            id: child.clone(),
        };
        self.sessions
            .fork_worktree_session(&source, target)
            .map_err(|error| match error {
                crate::session::persistence::SessionError::NotFound(_) => {
                    ApplicationError::presented(crate::i18n::UiMessage::new(
                        "worktree.fork_no_turn",
                    ))
                }
                crate::session::persistence::SessionError::UnsupportedFormat(_) => {
                    ApplicationError::presented(crate::i18n::UiMessage::new("worktree.fork_format"))
                }
                error => crate::application::error::session_error(error),
            })
    }
}

impl TrustedProjectApplication {
    pub(crate) fn managed_boundary(&self, id: &SessionId) -> Result<String, ApplicationError> {
        if !self
            .list_sessions()?
            .iter()
            .any(|s| s.id == *id && !s.archived)
        {
            return Err(ApplicationError::presented(crate::i18n::UiMessage::new(
                "worktree.fork_invalid",
            )));
        }
        self.sessions
            .completed_boundary(&self.session_key(id))
            .map_err(crate::application::error::session_error)
    }

    /// Resolve from the private operation book, never from a client-supplied
    /// child, cwd or repository selector. The lookup rechecks both file IDs.
    pub(crate) fn managed_task(
        &self,
        operation: &str,
        prepare: bool,
    ) -> Result<serde_json::Value, ApplicationError> {
        let invalid =
            || ApplicationError::presented(crate::i18n::UiMessage::new("worktree.fork_invalid"));
        let record = self
            .development()?
            .request(
                "git.worktree.operation",
                serde_json::json!({"managed":true,"operationId":operation}),
                None,
            )
            .map_err(|_| invalid())?;
        let task = &record["result"];
        let root = Path::new(task["cwd"].as_str().ok_or_else(invalid)?);
        if !self.control.is_project_trusted(&self.canonical_root)
            || !self.control.is_project_trusted(root)
        {
            return Err(ApplicationError::presented(crate::i18n::UiMessage::new(
                "host.project_untrusted",
            )));
        }
        if prepare && let Some(source) = task["sourceSession"].as_str() {
            let source = SessionId::new(source.to_owned());
            let id = SessionId::new(task["child"].as_str().ok_or_else(invalid)?.to_owned());
            let target = SessionKey {
                project: ProjectKey::from_cwd(root.to_str().ok_or_else(invalid)?),
                id,
            };
            self.sessions
                .continue_worktree(
                    &self.session_key(&source),
                    target,
                    task["sourceBoundary"].as_str().ok_or_else(invalid)?,
                )
                .map_err(crate::application::error::session_error)?;
        }
        Ok(task.clone())
    }

    pub(crate) fn finish_managed(
        &self,
        value: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let _maintenance = self
            .host_storage
            .parallel
            .maintenance(None)
            .map_err(|_| "git_busy")?;
        if self.worktree_handoff_busy() || !self.control.is_project_trusted(&self.canonical_root) {
            return Err("git_busy".into());
        }
        self.development()
            .map_err(|_| "host_closed")?
            .finish_managed(value)
    }
}
