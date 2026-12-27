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

fn ignored(project: &Project, name: &str) -> Result<bool, String> {
    let mut cmd = crate::project::git::command(project)?;
    // check-ignore rejects the global literal pathspec flag. Only names
    // without pathspec magic reach this point.
    cmd.args([
        "--no-literal-pathspecs",
        "check-ignore",
        "--quiet",
        "--",
        name,
    ]);
    let result = crate::process::capture_command(cmd, 4096, Duration::from_secs(10))?;
    Ok(result.status.code() != Some(1))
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
        || name.starts_with(['-', ':'])
        || ignored(local, name)?
        || ignored(&Project::new(root), name)?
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

fn git_idle(project: &Project) -> Result<bool, String> {
    let admin = PathBuf::from(git_text(project, &["rev-parse", "--absolute-git-dir"])?);
    for file in [
        "index.lock",
        "HEAD.lock",
        "MERGE_HEAD",
        "REBASE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-merge",
        "rebase-apply",
        "sequencer",
        "BISECT_START",
    ] {
        if !admin
            .join(file)
            .symlink_metadata()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// 判定托管工作树是否满足清理洁净条件（无未提交/忽略文件、无独有提交且未受保护）。
fn is_clean_target(
    repo: &Repository,
    target: &Project,
    entry: &Entry,
    tree_head: &str,
    snapshot: &carry::Snapshot,
    comparable: bool,
    changed: &[PathBuf],
) -> Result<bool, String> {
    if !comparable || !changed.is_empty() || entry.protected || !snapshot.paths().is_empty() {
        return Ok(false);
    }
    let status = git(
        target,
        [
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignored=matching",
            "--ignore-submodules=none",
        ],
    )?;
    Ok(status.is_empty()
        && git_text(target, &["reflog", "show", "--format=%H", "HEAD"])?
            .lines()
            .all(|h| h == tree_head)
        && repo.reachable(tree_head).is_ok())
}

fn review(
    repo: &Repository,
    cwd: &Path,
    store: &store::Store,
    entry: &Entry,
    value: &Value,
) -> Result<Value, String> {
    entry.verify(repo, cwd, store)?;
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
    if !git_idle(&target)? || !git_idle(&repo.source)? {
        return Err("git_busy".into());
    }
    let source = repo.resolve("HEAD")?;
    let local = carry::Snapshot::capture(&repo.source, &source)?;
    let snapshot = carry::Snapshot::capture(&target, &tree.head)?;
    let changed = changes(entry, &snapshot);
    let base_matches = entry.preview["head"] == tree.head;
    let comparable = base_matches && entry.staged.as_ref() == Some(&snapshot.staged_digest());
    let content = if comparable && source == tree.head {
        addition(repo, entry, &changed)
            .ok()
            .and_then(|(_, bytes)| String::from_utf8(bytes).ok())
    } else {
        None
    };
    let uncertain = entry.results.values().any(|r| r["done"] != true);
    let can_return = !uncertain && content.is_some();
    let clean = !uncertain
        && is_clean_target(
            repo, &target, entry, &tree.head, &snapshot, comparable, &changed,
        )?;
    let action = text(value, "action")?;
    // 存在半程不确定写入时仅允许只读 inspect 排查，提前阻断变更类预览。
    if uncertain && action != "inspect" {
        return Err("operation_unknown".into());
    }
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
    let mut view = json!({"action":action,"path":path,"cwd":entry.preview["cwd"],"branch":value["branch"],"head":tree.head,
        "operationId":entry.intent.operation_id,"base":entry.preview["head"],"baseMatches":base_matches,
        "files":comparable.then_some(changed),"content":content,"canReturn":can_return,"canClean":clean,"protected":entry.protected,"uncertain":uncertain});
    view["confirmation"] = json!(fingerprint(&(
        &view,
        &entry.target_stamp,
        local.signature,
        snapshot.signature
    ))?);
    Ok(view)
}

#[cfg(test)]
thread_local! { pub(in crate::development::git::worktree) static FAULT: std::cell::Cell<&'static str> = const { std::cell::Cell::new("") }; }

fn checkpoint(stage: &str) -> Result<(), String> {
    #[cfg(test)]
    if FAULT.with(|f| f.get() == stage) {
        return Err("git_changed".into());
    }
    let _ = stage;
    Ok(())
}

enum Prepared {
    Addition(cap_std::fs::Dir, PathBuf, Vec<u8>),
    Branch(String, String),
    Cleanup(PathBuf),
}

fn prepare(repo: &Repository, entry: &Entry, view: &Value) -> Result<Prepared, String> {
    let (path, _) = paths(entry)?;
    let head = text(view, "head")?;
    match text(view, "action")? {
        "return" => {
            let snapshot = carry::Snapshot::capture(&Project::new(path), head)?;
            let (file, bytes) = addition(repo, entry, &changes(entry, &snapshot))?;
            if view["files"] != json!([file])
                || view["content"].as_str().map(str::as_bytes) != Some(bytes.as_slice())
                || entry.staged.as_ref() != Some(&snapshot.staged_digest())
            {
                return Err("git_changed".into());
            }
            let parent =
                carry::open_parent(&carry::project_dir(&repo.source)?, &file, false).map_err(io)?;
            Ok(Prepared::Addition(parent, file, bytes))
        }
        "branch" => Ok(Prepared::Branch(
            text(view, "branch")?.to_owned(),
            head.to_owned(),
        )),
        "cleanup" => Ok(Prepared::Cleanup(path.to_owned())),
        _ => Err("invalid_request".into()),
    }
}

// A project file uses the user's umask. Private state still uses private_fs.
// Once linked, a sync/readback failure must keep the uncertain receipt.
fn publish_addition(
    dir: &cap_std::fs::Dir,
    path: &Path,
    bytes: &[u8],
    uncertain: &mut bool,
) -> Result<(), String> {
    use std::io::Write;
    let name = path.file_name().ok_or("path_denied")?;
    let tmp = format!(".clat-{}", uuid::Uuid::new_v4());
    let mut options = cap_std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    let mut f = dir.open_with(&tmp, &options).map_err(io)?;
    let result = (|| {
        f.write_all(bytes).map_err(io)?;
        f.sync_all().map_err(io)?;
        drop(f);
        checkpoint("before_link")?;
        dir.hard_link(&tmp, dir, name).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                "file_conflict".to_owned()
            } else {
                io(e)
            }
        })?;
        *uncertain = true;
        checkpoint("after_link")
    })();
    let _ = dir.remove_file(&tmp);
    result?;
    #[cfg(unix)]
    dir.open(".").and_then(|f| f.sync_all()).map_err(io)?;
    Ok(())
}

fn execute(repo: &Repository, plan: Prepared, uncertain: &mut bool) -> Result<(), String> {
    match plan {
        Prepared::Addition(parent, file, bytes) => {
            publish_addition(&parent, &file, &bytes, uncertain)?;
            if carry::read_regular(&carry::project_dir(&repo.source)?, &file)?
                .is_none_or(|(b, _)| b != bytes)
            {
                return Err("file_conflict".into());
            }
        }
        Prepared::Branch(branch, head) => {
            *uncertain = true;
            git(&repo.source, ["branch", "--no-track", "--", &branch, &head])?;
            if repo.resolve(&format!("refs/heads/{branch}"))? != head {
                return Err("git_changed".into());
            }
        }
        Prepared::Cleanup(path) => {
            *uncertain = true;
            git(
                &repo.source,
                [
                    OsString::from("worktree"),
                    "remove".into(),
                    "--".into(),
                    command::path_argument(&path),
                ],
            )?;
        }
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
        return review(repo, cwd, store, entry, value);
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
    let view = review(repo, cwd, store, entry, value)?;
    if view["confirmation"] != value["confirmation"] || view["action"] == "inspect" {
        return Err("git_changed".into());
    }
    if method == "git.worktree.preflight" {
        return Ok(view);
    }
    checkpoint("revalidate")?;
    if review(repo, cwd, store, entry, value)? != view {
        return Err("git_changed".into());
    }
    let plan = prepare(repo, entry, &view)?;
    // Never persist the contents of the reviewed file in the operation book.
    let mut summary = view.clone();
    summary.as_object_mut().unwrap().remove("content");
    let mut receipt = json!({"signature":signature,"review":summary,"done":false});
    book.rows
        .get_mut(&id)
        .unwrap()
        .results
        .insert(key.clone(), receipt.clone());
    store.save(FILE, &book)?;
    let entry = book.rows.get_mut(&id).unwrap();
    let mut uncertain = false;
    if let Err(e) = execute(repo, plan, &mut uncertain) {
        if !uncertain {
            entry.results.remove(&key);
            store.save(FILE, &book)?;
        }
        return Err(e);
    }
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
