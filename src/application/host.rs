//! Storage-root host. Client routing chooses a project handle; it never
//! replaces a process-global current project or duplicates a project's writer.

use super::host_storage::HostStorage;
use super::{ApplicationError, ProjectAuthorization, TrustedProjectApplication};
use crate::Project;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The unique collection of project runtimes for an already mounted root.
/// Closing a frontend drops its handle; idle projects can be unmounted without
/// dropping this host's storage-root lease.
pub struct HostApplication {
    pub(super) builtin_config: super::builtin_config::BuiltinConfig,
    pub(super) startup_availability: super::BuiltinAvailabilityMap,
    pub(super) projects: BTreeMap<PathBuf, Arc<Mutex<TrustedProjectApplication>>>,
    pub(super) storage: Arc<HostStorage>,
    pub(super) plugin_reviews: BTreeMap<String, super::plugin_control::PluginReview>,
}

#[cfg(test)]
impl TrustedProjectApplication {
    pub(crate) fn computer_use_activity_for_test(
        &self,
    ) -> Arc<crate::native_tools::ui_activity::Activity> {
        self.control.ui_activity.clone()
    }
}

impl HostApplication {
    /// Adopt the bootstrap project's lease and initialized control plane.
    pub fn new(application: TrustedProjectApplication) -> Self {
        let builtin_config = super::builtin_config::BuiltinConfig::new(&application);
        let startup_availability = application.builtin_availability();
        let storage = Arc::clone(&application.host_storage);
        let key = application.canonical_root.clone();
        let projects = BTreeMap::from([(key, Arc::new(Mutex::new(application)))]);
        Self {
            projects,
            builtin_config,
            startup_availability,
            storage,
            plugin_reviews: BTreeMap::new(),
        }
    }

    pub fn storage_root(&self) -> &Path {
        self.storage.root()
    }

    pub(crate) fn computer_use_activity(&self) -> Arc<crate::native_tools::ui_activity::Activity> {
        self.storage.control.ui_activity.clone()
    }

    /// Attach only to a trusted project. A missing trust decision is an error,
    /// not an implicit grant derived from access to the host's transport.
    pub fn attach(
        &mut self,
        project: Project,
    ) -> Result<Arc<Mutex<TrustedProjectApplication>>, ApplicationError> {
        self.attach_inner(project, false)
    }

    pub(crate) fn attach_for_session(
        &mut self,
        project: Project,
        session: crate::SessionId,
    ) -> Result<Arc<Mutex<TrustedProjectApplication>>, ApplicationError> {
        let root = project
            .root()
            .canonicalize()
            .map_err(|error| ApplicationError::new(format!("cannot resolve project: {error}")))?;
        if let Some(application) = self.projects.get(&root) {
            return Ok(Arc::clone(application));
        }
        let application = TrustedProjectApplication::mount_in_host_for_session(
            Project::new(&root),
            Arc::clone(&self.storage),
            session,
        )?;
        let application = Arc::new(Mutex::new(application));
        self.projects.insert(root, Arc::clone(&application));
        Ok(application)
    }

    /// Explicit user consent, subject to the same core trust gate as bootstrap.
    pub fn authorize_and_attach(
        &mut self,
        project: Project,
        _authorization: ProjectAuthorization,
    ) -> Result<Arc<Mutex<TrustedProjectApplication>>, ApplicationError> {
        self.attach_inner(project, true)
    }

    fn attach_inner(
        &mut self,
        project: Project,
        authorize: bool,
    ) -> Result<Arc<Mutex<TrustedProjectApplication>>, ApplicationError> {
        let root = project
            .root()
            .canonicalize()
            .map_err(|error| ApplicationError::new(format!("cannot resolve project: {error}")))?;
        if !root.is_dir() {
            return Err(ApplicationError::new("project must be a directory"));
        }
        if let Some(application) = self.projects.get(&root) {
            return Ok(Arc::clone(application));
        }
        let application = TrustedProjectApplication::mount_in_host(
            Project::new(&root),
            Arc::clone(&self.storage),
            authorize,
            None,
            true,
        )?;
        let application = Arc::new(Mutex::new(application));
        self.projects.insert(root, Arc::clone(&application));
        Ok(application)
    }

    pub fn project_roots(&self) -> Vec<PathBuf> {
        self.projects.keys().cloned().collect()
    }

    pub fn is_project_trusted(&self, project: &Project) -> bool {
        self.storage.control.is_project_trusted(project.root())
    }

    /// Unmount only a quiescent, uniquely owned project. Failure to obtain
    /// unique ownership leaves the registry intact, including Weak-upgrade races.
    pub fn unmount_idle(&mut self, root: &Path) -> Result<bool, ApplicationError> {
        let Some(project) = self.projects.get(root) else {
            return Ok(false);
        };
        if Arc::strong_count(project) != 1 {
            return Ok(false);
        }
        {
            let app = project.lock().expect("application lock");
            if app
                .active_run
                .as_ref()
                .is_some_and(|run| !run.is_finished())
                || app
                    .active_compaction
                    .as_ref()
                    .is_some_and(|compact| !compact.is_finished())
                || app.draft_images.has_live_drafts()
                || app.has_development_work()
                || app.has_utility_work()
                || app.has_background_jobs()
                || app.has_automatic_work()
                || app.has_schedule_rules(None)?
            {
                return Ok(false);
            }
        }
        let project = self.projects.remove(root).expect("mounted project");
        let project = match Arc::try_unwrap(project) {
            Ok(project) => project,
            Err(project) => {
                self.projects.insert(root.to_path_buf(), project);
                return Ok(false);
            }
        };
        project
            .into_inner()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .close()?;
        Ok(true)
    }

    /// Stop project producers while retaining the root lease. Outstanding
    /// transport handles must be drained first; failure leaves the host intact.
    pub fn close(&mut self) -> Result<(), ApplicationError> {
        self.take_for_close()?()
    }

    pub(crate) fn take_for_close(
        &mut self,
    ) -> Result<impl FnOnce() -> Result<(), ApplicationError> + use<>, ApplicationError> {
        if self
            .projects
            .values()
            .any(|project| Arc::strong_count(project) != 1)
        {
            return Err(ApplicationError::new(
                "host still has attached project handles",
            ));
        }
        self.plugin_reviews.clear();
        let projects = std::mem::take(&mut self.projects);
        Ok(move || {
            let mut errors = Vec::new();
            for project in projects.into_values() {
                let application = Arc::try_unwrap(project)
                    .map_err(|_| {
                        ApplicationError::new("project ownership changed during host close")
                    })?
                    .into_inner()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if let Err(error) = application.close() {
                    errors.push(error.to_string());
                }
            }
            if errors.is_empty() {
                Ok(())
            } else {
                Err(ApplicationError::new(errors.join("; ")))
            }
        })
    }
}
