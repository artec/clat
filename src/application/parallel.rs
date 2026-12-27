//! Workspaces own shared storage. Each attached session has an independent
//! composition so even plugin callbacks with no thread affinity stay isolated.
use super::*;
use crate::session::key::{ProjectKey, SessionKey};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
struct Registry {
    attached: HashSet<SessionKey>,
    workers: HashMap<ProjectKey, usize>,
    // None covers Host-wide plugin maintenance. Some covers one directory.
    maintenance: HashSet<Option<ProjectKey>>,
    #[cfg(test)]
    test_project_limit: Option<usize>,
}

pub(super) struct Capacity {
    registry: Mutex<Registry>,
    host_limit: usize,
    project_limit: usize,
}

impl Default for Capacity {
    fn default() -> Self {
        fn limit(name: &str, fallback: usize) -> usize {
            std::env::var(name)
                .ok()
                .and_then(|s| s.parse().ok())
                .filter(|n| (1..=64).contains(n))
                .unwrap_or(fallback)
        }
        Self {
            registry: Default::default(),
            host_limit: limit("CLAT_HOST_RUN_LIMIT", 16),
            project_limit: limit("CLAT_PROJECT_RUN_LIMIT", 4),
        }
    }
}

fn error(key: &'static str) -> ApplicationError {
    ApplicationError::presented(crate::i18n::UiMessage::new(key))
}

/// Lives until the last worker resource is released, including unwind and
/// failures between spawn and the durable admission witness.
pub(crate) struct Permit {
    owner: Arc<Capacity>,
    project: ProjectKey,
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut state = self.owner.registry.lock().expect("session registry");
        let n = state
            .workers
            .get_mut(&self.project)
            .expect("reserved worker");
        *n -= 1;
        if *n == 0 {
            state.workers.remove(&self.project);
        }
    }
}

pub(super) struct Binding {
    owner: Arc<Capacity>,
    pub(super) key: SessionKey,
}

impl Drop for Binding {
    fn drop(&mut self) {
        self.owner
            .registry
            .lock()
            .expect("session registry")
            .attached
            .remove(&self.key);
    }
}

pub(super) struct Maintenance(Arc<Capacity>, Option<ProjectKey>);
impl Drop for Maintenance {
    fn drop(&mut self) {
        self.0
            .registry
            .lock()
            .expect("session registry")
            .maintenance
            .remove(&self.1);
    }
}

impl Capacity {
    fn project_limit(&self, _state: &Registry) -> usize {
        #[cfg(test)]
        if let Some(limit) = _state.test_project_limit {
            return limit;
        }
        self.project_limit
    }

    pub(super) fn maintenance(
        self: &Arc<Self>,
        project: Option<ProjectKey>,
    ) -> Result<Maintenance, ApplicationError> {
        let mut state = self.registry.lock().expect("session registry");
        let busy = match project.as_ref() {
            None => !state.workers.is_empty() || !state.maintenance.is_empty(),
            Some(key) => {
                state.workers.contains_key(key)
                    || state.maintenance.contains(&None)
                    || state.maintenance.contains(&project)
            }
        };
        if busy {
            return Err(error("session.runtime_maintenance"));
        }
        state.maintenance.insert(project.clone());
        Ok(Maintenance(self.clone(), project))
    }

    fn attach(self: &Arc<Self>, key: SessionKey) -> Result<Binding, ApplicationError> {
        let mut state = self.registry.lock().expect("session registry");
        if state.attached.contains(&key) {
            return Err(error("session.runtime_attached"));
        }
        if state.attached.len() >= self.host_limit
            || state
                .attached
                .iter()
                .filter(|s| s.project == key.project)
                .count()
                >= self.project_limit(&state)
        {
            return Err(error("session.runtime_limit"));
        }
        state.attached.insert(key.clone());
        Ok(Binding {
            owner: self.clone(),
            key,
        })
    }

    fn reserve(
        self: &Arc<Self>,
        project: ProjectKey,
        confirmed: bool,
    ) -> Result<Permit, ApplicationError> {
        let mut state = self.registry.lock().expect("session registry");
        let n = state.workers.get(&project).copied().unwrap_or(0);
        if state.maintenance.contains(&None) || state.maintenance.contains(&Some(project.clone())) {
            return Err(error("session.runtime_maintenance"));
        }
        let limit = self.project_limit(&state);
        if n >= limit || state.workers.values().sum::<usize>() >= self.host_limit {
            return Err(error("session.runtime_limit"));
        }
        // Read-only mode can still ask to elevate. Never infer safety from
        // model intent or reuse one client's consent for later admissions.
        if n != 0 && !confirmed {
            return Err(error("session.shared_directory"));
        }
        state.workers.insert(project.clone(), n + 1);
        Ok(Permit {
            owner: self.clone(),
            project,
        })
    }
}

pub(crate) struct SessionMount {
    pub(super) storage: Arc<host_storage::HostStorage>,
    pub(super) binding: Binding,
    pub(super) sessions: Arc<SessionService>,
    pub(super) jobs: Option<Arc<crate::background_jobs::JobRegistry>>,
    pub(super) project: Project,
    pub(super) resume: bool,
    pub(super) providers: Option<Vec<Arc<dyn crate::plugin::Plugin>>>,
    pub(super) modes: bool,
}

impl SessionMount {
    pub(crate) fn mount(self) -> Result<TrustedProjectApplication, ApplicationError> {
        TrustedProjectApplication::mount_scoped(self)
    }
}

impl ApplicationError {
    pub(crate) fn is_session_contention(&self) -> bool {
        matches!(
            self.presentation().key.as_str(),
            "session.runtime_maintenance"
                | "session.runtime_attached"
                | "session.shared_directory"
                | "session.runtime_limit"
        )
    }
}

impl TrustedProjectApplication {
    pub(crate) fn prepare_session_mount(
        &self,
        id: Option<SessionId>,
    ) -> Result<SessionMount, ApplicationError> {
        let resume = id.is_some();
        let id = id.unwrap_or_else(SessionId::generate);
        self.prepare_named_mount(id, resume)
    }

    pub(crate) fn prepare_reserved_mount(
        &self,
        id: SessionId,
    ) -> Result<SessionMount, ApplicationError> {
        let resume = self
            .sessions
            .session_exists(&self.session_key(&id))
            .map_err(super::session_error)?;
        self.prepare_named_mount(id, resume)
    }

    fn prepare_named_mount(
        &self,
        id: SessionId,
        resume: bool,
    ) -> Result<SessionMount, ApplicationError> {
        if self.binding.is_some()
            || self.selection.as_ref() == Some(&id)
            || self
                .active_run
                .as_ref()
                .is_some_and(|r| !r.is_finished() && r.session_id() == Some(&id))
        {
            return Err(error("session.runtime_attached"));
        }
        if resume
            && (!self
                .sessions
                .session_exists(&self.session_key(&id))
                .map_err(super::session_error)?
                || self.selection_is_archived(&id)?)
        {
            return Err(error("pages.conversation_unavailable"));
        }
        let binding = self.host_storage.parallel.attach(self.session_key(&id))?;
        Ok(SessionMount {
            storage: self.host_storage.clone(),
            binding,
            sessions: self.sessions.detached_selection(),
            jobs: self.jobs.clone(),
            project: Project::new(self.canonical_root.clone()),
            resume,
            providers: self.provider_plugins.clone(),
            modes: self.permission_modes_enabled,
        })
    }

    pub(crate) fn has_project_service_work(&self) -> bool {
        self.binding.is_none() && (self.has_automatic_work() || self.has_active_acp())
    }

    /// 返回附着会话固定的逻辑会话 ID（只读，供通知路由无锁匹配）。
    pub(crate) fn bound_session_id(&self) -> Option<&str> {
        self.binding.as_ref().map(|binding| binding.key.id.as_str())
    }

    pub(crate) fn directory_in_use(&self) -> bool {
        let state = self
            .host_storage
            .parallel
            .registry
            .lock()
            .expect("session registry");
        state.workers.contains_key(&self.project_key())
    }

    pub(crate) fn project_routes_full(&self) -> bool {
        let capacity = &self.host_storage.parallel;
        let state = capacity.registry.lock().expect("session registry");
        let key = self.project_key();
        state.attached.iter().filter(|s| s.project == key).count() >= capacity.project_limit(&state)
    }

    pub(super) fn automatic_capacity_available(&self) -> bool {
        let capacity = &self.host_storage.parallel;
        let state = capacity.registry.lock().expect("session registry");
        let key = self.project_key();
        !state.workers.contains_key(&key)
            && !state.maintenance.contains(&None)
            && !state.maintenance.contains(&Some(key))
            && state.workers.values().sum::<usize>() < capacity.host_limit
    }

    #[cfg(test)]
    pub(crate) fn limit_project_for_test(&self, n: usize) {
        self.host_storage
            .parallel
            .registry
            .lock()
            .unwrap()
            .test_project_limit = Some(n);
    }

    #[cfg(test)]
    pub(crate) fn set_attached_test_provider(&mut self, provider: Arc<dyn crate::plugin::Plugin>) {
        self.provider_plugins = Some(vec![provider]);
    }

    pub(super) fn reserve_worker(&self, confirmed: bool) -> Result<Permit, ApplicationError> {
        if crate::development::check_managed_target(self.control.root_path(), &self.canonical_root)
            .map_err(|_| error("worktree.fork_invalid"))?
            && !self.control.is_project_trusted(&self.canonical_root)
        {
            return Err(error("worktree.fork_invalid"));
        }
        self.host_storage
            .parallel
            .reserve(self.project_key(), confirmed)
    }

    pub(super) fn check_session_owner(&self, id: &SessionId) -> Result<(), ApplicationError> {
        let key = self.session_key(id);
        if let Some(binding) = &self.binding {
            if binding.key != key {
                return Err(error("session.runtime_attached"));
            }
        } else if self
            .host_storage
            .parallel
            .registry
            .lock()
            .expect("session registry")
            .attached
            .contains(&key)
        {
            return Err(error("session.runtime_attached"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parallel_capacity_counts_per_project_and_host_and_releases_on_drop() {
        let capacity = Arc::new(Capacity {
            host_limit: 3,
            project_limit: 2,
            registry: Default::default(),
        });
        let a = ProjectKey::from_cwd("/a");
        let b = ProjectKey::from_cwd("/b");
        let key = |project| SessionKey {
            project,
            id: SessionId::new("same".to_string()),
        };
        let binding = capacity.attach(key(a.clone())).unwrap();
        assert!(capacity.attach(key(a.clone())).is_err());
        let _other = capacity.attach(key(b.clone())).unwrap();
        drop(binding);
        let _new = capacity.attach(key(a.clone())).unwrap();
        let global = capacity.maintenance(None).unwrap();
        assert!(capacity.reserve(a.clone(), true).is_err());
        assert!(capacity.reserve(b.clone(), false).is_err());
        drop(global);
        let restore = capacity.maintenance(Some(a.clone())).unwrap();
        assert!(capacity.maintenance(None).is_err());
        assert!(capacity.reserve(a.clone(), true).is_err());
        assert!(capacity.reserve(b.clone(), false).is_ok());
        drop(restore);
        let first = capacity.reserve(a.clone(), false).unwrap();
        assert!(capacity.maintenance(None).is_err());
        assert!(capacity.reserve(a.clone(), false).is_err());
        let second = capacity.reserve(a.clone(), true).unwrap();
        assert!(capacity.reserve(a.clone(), true).is_err());
        let _third = capacity.reserve(b.clone(), false).unwrap();
        assert!(capacity.reserve(b.clone(), true).is_err());
        drop(first);
        let _fourth = capacity.reserve(b, true).unwrap();
        drop(second);
        assert!(capacity.reserve(a, false).is_ok());
    }
}
