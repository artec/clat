//! User-owned Git worktree operations. Project routing stays in Application and Host.
use super::*;
use serde_json::json;
use std::ffi::{OsStr, OsString};
use std::time::Duration;

mod carry;
mod managed;
pub(crate) use managed::check_managed_target;
mod operation;
mod repository;

use operation::{Intent, Registry};
use repository::Repository;

const STATE_FILE: &str = "worktrees.json";

pub(crate) fn verify_linked_destination(source: &Project, target: &Project) -> Result<(), String> {
    let repo = Repository::open(source)?;
    let target_repo = Repository::open(target)?;
    if repo.common != target_repo.common
        || repo.source == target_repo.source
        || target_repo.source.root() != target.root()
        || !repo
            .trees
            .iter()
            .any(|tree| tree.path == target.root() && !tree.missing && !tree.bare)
    {
        return Err("worktree_not_found".into());
    }
    Ok(())
}

impl GitService {
    pub(super) fn worktree_request(&self, method: &str, value: &Value) -> Result<Value, String> {
        let repo = Repository::open(&self.project)?;
        let lock = command::repo_lock(&repo.source)?;
        let _guard = lock.lock().map_err(|_| "git_busy")?;
        let current = Repository::open(&self.project)?;
        if current.common != repo.common || current.source.root() != repo.source.root() {
            return Err("git_changed".into());
        }
        let repo = current;
        let store = store::Store::new(
            self.store
                .root_ancestor()
                .join("worktrees")
                .join(digest(repo.common.as_os_str().as_encoded_bytes())),
        );
        if method.starts_with("git.worktree.auto.")
            || matches!(
                method,
                "git.worktree.review" | "git.worktree.finish" | "git.worktree.preflight"
            )
            || (method == "git.worktree.preview" && value["action"] == "managed")
            || (method == "git.worktree.apply" && value["intent"]["action"] == "managed")
            || (method == "git.worktree.operation" && value["managed"] == true)
        {
            return managed::request(&repo, &self.project, &store, method, value);
        }
        let mut registry: Registry = store.load_existing(STATE_FILE)?;
        match method {
            "git.worktree.list" => {
                let mut result = repo.list(&registry)?;
                managed::list(&repo, &self.project, &store, &mut result)?;
                Ok(result)
            }
            "git.worktree.operation" => registry.operation(&identity(value, "operationId")?),
            "git.worktree.preview" => Ok(serde_json::to_value(repo.preview(
                &registry,
                serde_json::from_value(value.clone()).map_err(|_| "invalid_request")?,
            )?)
            .map_err(|_| "invalid_state")?),
            "git.worktree.apply" => {
                let id = identity(value, "operationId")?;
                let intent: Intent = serde_json::from_value(value["intent"].clone())
                    .map_err(|_| "invalid_request")?;
                let confirmation = text(value, "confirmation")?;
                repo.apply(&store, &mut registry, id, intent, confirmation)
            }
            _ => Err("unknown_method".into()),
        }
    }
}

fn git<I, S>(project: &Project, args: I) -> Result<Vec<u8>, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut cmd = crate::project::git::command(project)?;
    // A known regular executable cannot contain hook programs, even when
    // Git resolves hook filenames relative to an otherwise hostile checkout.
    let executable = std::env::current_exe().map_err(io)?;
    let mut hook_path = OsString::from("core.hooksPath=");
    hook_path.push(executable);
    cmd.arg("-c")
        .arg(hook_path)
        .args(["-c", "submodule.recurse=false"]);
    cmd.env("GIT_ALLOW_PROTOCOL", "");
    #[cfg(windows)]
    cmd.args(["-c", "core.longpaths=true"]);
    cmd.args(args);
    let result = crate::process::capture_command(cmd, 16 * 1024 * 1024, Duration::from_secs(30))?;
    if !result.status.success() {
        return Err(format!(
            "git_failed:{}",
            crate::redact::redact_secrets(&String::from_utf8_lossy(&result.stderr))
        ));
    }
    Ok(result.stdout)
}

fn git_text(project: &Project, args: &[&str]) -> Result<String, String> {
    let output = String::from_utf8(git(project, args)?).map_err(|_| "git_encoding")?;
    Ok(output.trim_end_matches(['\n', '\r']).to_owned())
}

#[cfg(test)]
mod tests;
