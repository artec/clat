//! Review only the change since creation. A single no-replace publication
//! is atomic. Never approximate a multi-file transaction with a copy loop.
use super::*;
use std::collections::BTreeSet;

fn changes(entry: &Entry, snapshot: &carry::Snapshot) -> Vec<PathBuf> {
    let current = snapshot.hashes();
    current
        .keys()
        .chain(entry.baseline.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|p| entry.baseline.get(*p) != current.get(*p))
        .cloned()
        .collect()
}

fn addition(
    repo: &Repository,
    entry: &Entry,
    paths_changed: &[PathBuf],
) -> Result<(PathBuf, Vec<u8>), String> {
    let [path] = paths_changed else {
        return Err("submission_conflicts".into());
    };
    let (root, cwd) = paths(entry)?;
    let local = &repo.source;
    let name = path.to_str().ok_or("git_encoding")?;
    if !root.join(path).starts_with(cwd)
        || entry.baseline.contains_key(path)
        || !name.is_ascii()
        || name.contains(['*', '?', '[', ']'])
        || name.starts_with('-')
        || !git(local, ["ls-files", "-z", "--", name])?.is_empty()
        || !git(local, ["ls-tree", "-z", "HEAD", "--", name])?.is_empty()
        || !git(&Project::new(root), ["ls-files", "-z", "--", name])?.is_empty()
    {
        return Err("submission_conflicts".into());
    }
    let source = carry::project_dir(local)?;
    let parent = carry::open_parent(&source, path, false).map_err(io)?;
    let file = path.file_name().ok_or("path_denied")?;
    if !parent
        .symlink_metadata(file)
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        || parent
            .entries()
            .map_err(io)?
            .any(|f| f.map_or(true, |e| e.file_name().eq_ignore_ascii_case(file)))
    {
        return Err("submission_conflicts".into());
    }
    let (bytes, mode) = carry::read_regular(&carry::project_dir(&Project::new(root))?, path)?
        .ok_or("submission_conflicts")?;
    #[cfg(unix)]
    {
        use cap_std::fs::PermissionsExt;
        if mode.mode() & 0o7111 != 0 {
            return Err("submission_conflicts".into());
        }
    }
    if mode.readonly()
        || bytes.len() > 1024 * 1024
        || bytes.contains(&0)
        || std::str::from_utf8(&bytes).is_err()
    {
        return Err("submission_conflicts".into());
    }
    Ok((path.clone(), bytes))
}

fn review(repo: &Repository, cwd: &Path, entry: &Entry, value: &Value) -> Result<Value, String> {
    entry.verify(repo, cwd)?;
    let (path, _) = paths(entry)?;
    if value["path"] != entry.preview["path"] {
        return Err("path_denied".into());
    }
    let tree = repo
        .trees
        .iter()
        .find(|t| t.path == path && !t.locked && t.branch.is_none())
        .ok_or("worktree_remove_denied")?;
    let target = Project::new(path);
    let source = repo.resolve("HEAD")?;
    let local = carry::Snapshot::capture(&repo.source, &source)?;
    let snapshot = carry::Snapshot::capture(&target, &tree.head)?;
    let changed = changes(entry, &snapshot);
    let base_matches = entry.preview["head"] == tree.head;
    let can_return = base_matches && source == tree.head && addition(repo, entry, &changed).is_ok();
    let clean = base_matches
        && !entry.protected
        && snapshot.paths().is_empty()
        && git(
            &target,
            [
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=all",
                "--ignored=matching",
                "--ignore-submodules=none",
            ],
        )?
        .is_empty()
        && repo.reachable(&tree.head).is_ok();
    let action = text(value, "action")?;
    match action {
        "inspect" => {}
        "return" if can_return => {}
        "cleanup" if clean => {}
        "branch" if !entry.protected => {
            let name = text(value, "branch")?;
            repo.validate_branch(name)?;
            repo.check_branch_availability(name, false)?;
        }
        "cleanup" => return Err("worktree_remove_denied".into()),
        _ => return Err("submission_conflicts".into()),
    }
    let mut view = json!({"action":action,"path":path,"branch":value["branch"],"head":tree.head,
        "operationId":entry.intent.operation_id,"base":entry.preview["head"],"baseMatches":base_matches,
        "files":changed,"canReturn":can_return,"canClean":clean,"protected":entry.protected});
    view["confirmation"] = json!(fingerprint(&(
        &view,
        &entry.target_stamp,
        local.signature,
        snapshot.signature
    ))?);
    Ok(view)
}

fn execute(repo: &Repository, entry: &Entry, review: &Value) -> Result<(), String> {
    let (path, _) = paths(entry)?;
    let head = text(review, "head")?;
    match text(review, "action")? {
        "return" => {
            let snapshot = carry::Snapshot::capture(&Project::new(path), head)?;
            let (file, bytes) = addition(repo, entry, &changes(entry, &snapshot))?;
            let parent =
                carry::open_parent(&carry::project_dir(&repo.source)?, &file, false).map_err(io)?;
            let name = file
                .file_name()
                .and_then(OsStr::to_str)
                .ok_or("path_denied")?;
            crate::private_fs::write_bytes_new_atomic_in_dir(&parent, name, &bytes)?;
            if carry::read_regular(&carry::project_dir(&repo.source)?, &file)?
                .is_none_or(|(b, _)| b != bytes)
            {
                return Err("file_conflict".into());
            }
        }
        "branch" => {
            let branch = text(review, "branch")?;
            git(&repo.source, ["branch", "--no-track", "--", branch, head])?;
            if repo.resolve(&format!("refs/heads/{branch}"))? != head {
                return Err("git_changed".into());
            }
        }
        "cleanup" => {
            git(
                &repo.source,
                [
                    OsString::from("worktree"),
                    "remove".into(),
                    "--".into(),
                    command::path_argument(path),
                ],
            )?;
        }
        _ => return Err("invalid_request".into()),
    }
    Ok(())
}

pub(super) fn request(
    repo: &Repository,
    cwd: &Path,
    store: &store::Store,
    mut book: Book,
    method: &str,
    value: &Value,
) -> Result<Value, String> {
    let id = identity(value, "operationId")?;
    let entry = book.rows.get(&id).ok_or("worktree_not_found")?;
    if method == "git.worktree.review" {
        return review(repo, cwd, entry, value);
    }
    let key = identity(value, "requestId")?;
    let signature = fingerprint(value)?;
    if value["confirmed"] != true || entry.preview["sourceStamp"] != source_stamp(repo, cwd)? {
        return Err("path_denied".into());
    }
    if let Some(saved) = entry.results.get(&key) {
        if saved["signature"] != signature {
            return Err("operation_conflict".into());
        }
        if saved["done"] != true {
            return Err("operation_unknown".into());
        }
        return Ok(saved.clone());
    }
    if entry.results.values().any(|r| r["done"] != true) {
        return Err("operation_unknown".into());
    }
    let view = review(repo, cwd, entry, value)?;
    if view["confirmation"] != value["confirmation"] || view["action"] == "inspect" {
        return Err("git_changed".into());
    }
    let mut receipt = json!({"signature":signature,"review":view,"done":false});
    book.rows
        .get_mut(&id)
        .unwrap()
        .results
        .insert(key.clone(), receipt.clone());
    store.save(FILE, &book)?;
    let entry = book.rows.get_mut(&id).unwrap();
    if review(repo, cwd, entry, value)? != view {
        return Err("git_changed".into());
    }
    execute(repo, entry, &view)?;
    if view["action"] == "cleanup" {
        entry.phase = "removed".into();
    }
    if view["action"] == "branch" {
        entry.protected = true;
    }
    receipt["done"] = json!(true);
    entry.results.insert(key, receipt.clone());
    store.save(FILE, &book)?;
    Ok(receipt)
}
