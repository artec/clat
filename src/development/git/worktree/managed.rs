//! Versioned outside worktrees.json so an older branch-only writer cannot
//! discard ownership or interpret a detached tree as one it may remove.
use super::*;

mod results;
const FILE: &str = "managed-v1.json";

#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Book {
    rows: BTreeMap<String, Entry>,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Intent {
    action: String,
    operation_id: String,
    client_message_id: String,
    #[serde(default)]
    carry: bool,
    base: Option<String>,
    source_session: Option<String>,
    source_boundary: Option<String>,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Entry {
    intent: Intent,
    preview: Value,
    child: String,
    marker: String,
    target_stamp: Option<String>,
    baseline: BTreeMap<PathBuf, String>,
    phase: String,
    protected: bool,
    results: BTreeMap<String, Value>,
}

fn fingerprint<T: Serialize>(value: &T) -> Result<String, String> {
    Ok(digest(
        &serde_json::to_vec(value).map_err(|_| "invalid_state")?,
    ))
}

fn stamp(path: &Path) -> Result<String, String> {
    if path.canonicalize().map_err(io)? != path {
        return Err("path_denied".into());
    }
    let m = path.symlink_metadata().map_err(io)?;
    if !m.is_dir() {
        return Err("path_denied".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(format!("{}:{}:{:?}", m.dev(), m.ino(), m.created().ok()))
    }
    #[cfg(not(unix))]
    {
        Ok(format!("{:?}", m.created().map_err(io)?))
    }
}

fn source_stamp(repo: &Repository, cwd: &Path) -> Result<String, String> {
    fingerprint(&(
        cwd,
        stamp(cwd)?,
        repo.source.root(),
        stamp(repo.source.root())?,
        &repo.common,
        stamp(&repo.common)?,
    ))
}

fn paths(entry: &Entry) -> Result<(&Path, &Path), String> {
    Ok((
        Path::new(text(&entry.preview, "path")?),
        Path::new(text(&entry.preview, "cwd")?),
    ))
}

fn target_stamp(repo: &Repository, entry: &Entry) -> Result<String, String> {
    let (path, cwd) = paths(entry)?;
    if !repo.identity_matches(path, &entry.marker) || !cwd.starts_with(path) {
        return Err("worktree_not_found".into());
    }
    let actual = Repository::open(&Project::new(cwd))?;
    if actual.common != repo.common
        || actual.source.root() != path
        || !actual
            .trees
            .iter()
            .any(|t| t.path == path && !t.missing && !t.bare)
    {
        return Err("worktree_not_found".into());
    }
    let admin = PathBuf::from(git_text(
        &actual.source,
        &["rev-parse", "--absolute-git-dir"],
    )?)
    .canonicalize()
    .map_err(io)?;
    fingerprint(&(stamp(path)?, stamp(cwd)?, stamp(&admin)?, admin))
}

impl Entry {
    fn verify(&self, repo: &Repository, cwd: &Path) -> Result<(), String> {
        if self.phase != "created"
            || self.preview["sourceStamp"] != source_stamp(repo, cwd)?
            || self.target_stamp.as_deref() != Some(&target_stamp(repo, self)?)
        {
            return Err("git_changed".into());
        }
        Ok(())
    }

    fn result(&self) -> Value {
        json!({"action":"managed","operationId":self.intent.operation_id,
            "child":self.child,"clientMessageId":self.intent.client_message_id,
            "path":self.preview["path"],"cwd":self.preview["cwd"],"head":self.preview["head"],
            "sourceSession":self.intent.source_session,"sourceBoundary":self.intent.source_boundary,
            "branch":null,"protected":self.protected})
    }
}

fn preview(repo: &Repository, cwd: &Path, intent: &Intent) -> Result<Value, String> {
    let id = &intent.operation_id;
    if !uuid::Uuid::parse_str(id).is_ok_and(|v| v.to_string() == *id)
        || intent.client_message_id.trim().is_empty()
        || intent.client_message_id.len() > 200
        || intent.source_session.is_some() != intent.source_boundary.is_some()
    {
        return Err("invalid_request".into());
    }
    let requested = repo.default_destination(&format!("task-{id}"))?;
    let path = repo.check_destination(&requested)?;
    if path != requested {
        return Err("path_denied".into());
    }
    let relative = cwd
        .strip_prefix(repo.source.root())
        .map_err(|_| "path_denied")?;
    let head = repo.resolve(intent.base.as_deref().unwrap_or("HEAD"))?;
    let current = repo.resolve("HEAD")?;
    if intent.carry && head != current {
        return Err("git_changed".into());
    }
    let snapshot = carry::Snapshot::capture(&repo.source, &current)?;
    let mut view = json!({"action":"managed","source":cwd,"sourceStamp":source_stamp(repo,cwd)?,
        "path":path,"cwd":if relative.as_os_str().is_empty(){path.clone()}else{path.join(relative)},"head":head,"carry":intent.carry,
        "sourceSignature":snapshot.signature,"files":snapshot.paths(),"branch":null});
    view["confirmation"] = json!(fingerprint(&(intent, &view))?);
    Ok(view)
}

fn publish(repo: &Repository, store: &store::Store, entry: &mut Entry) -> Result<(), String> {
    let (path, _) = paths(entry)?;
    let head = text(&entry.preview, "head")?;
    let snapshot = if entry.intent.carry {
        let snap = carry::Snapshot::capture(&repo.source, head)?;
        if entry.preview["sourceSignature"] != snap.signature {
            return Err("git_changed".into());
        }
        Some(snap)
    } else {
        None
    };
    repo.create_detached(path, head)?;
    let target = Project::new(path);
    if let Some(snap) = snapshot {
        snap.apply(&target, store)?;
        if carry::Snapshot::capture(&repo.source, head)?.signature != snap.signature {
            return Err("git_changed".into());
        }
    }
    let baseline = carry::Snapshot::capture(&target, head)?;
    if (entry.intent.carry && baseline.signature != entry.preview["sourceSignature"])
        || (!entry.intent.carry && !baseline.paths().is_empty())
    {
        return Err("git_changed".into());
    }
    repo.write_identity(path, &entry.marker)?;
    entry.baseline = baseline.hashes();
    entry.target_stamp = Some(target_stamp(repo, entry)?);
    entry.phase = "created".into();
    Ok(())
}

fn apply(
    repo: &Repository,
    cwd: &Path,
    store: &store::Store,
    mut book: Book,
    value: &Value,
    intent: Intent,
) -> Result<Value, String> {
    let id = identity(value, "operationId")?;
    let confirmation = text(value, "confirmation")?;
    if id != intent.operation_id {
        return Err("operation_conflict".into());
    }
    if let Some(entry) = book.rows.get(&id) {
        if fingerprint(&entry.intent)? != fingerprint(&intent)?
            || entry.preview["confirmation"] != confirmation
        {
            return Err("operation_conflict".into());
        }
        if entry.phase == "creating" {
            return Err(format!(
                "worktree_operation_pending:{}",
                text(&entry.preview, "path")?
            ));
        }
        entry.verify(repo, cwd)?;
        return Ok(entry.result());
    }
    let view = preview(repo, cwd, &intent)?;
    if view["confirmation"] != confirmation {
        return Err("git_changed".into());
    }
    let private = store.root_ancestor();
    if Path::new(text(&view, "path")?).starts_with(private.canonicalize().unwrap_or(private)) {
        return Err("path_denied".into());
    }
    book.rows.insert(
        id.clone(),
        Entry {
            intent,
            preview: view,
            marker: uuid::Uuid::new_v4().to_string(),
            child: uuid::Uuid::new_v4().to_string(),
            target_stamp: None,
            baseline: BTreeMap::new(),
            phase: "creating".into(),
            protected: false,
            results: BTreeMap::new(),
        },
    );
    store.save(FILE, &book)?;
    let entry = book.rows.get_mut(&id).ok_or("invalid_state")?;
    publish(repo, store, entry)?;
    let result = entry.result();
    store.save(FILE, &book)?;
    Ok(result)
}

pub(super) fn request(
    repo: &Repository,
    project: &Project,
    store: &store::Store,
    method: &str,
    value: &Value,
) -> Result<Value, String> {
    let cwd = project.root().canonicalize().map_err(io)?;
    let book: Book = store.load_existing(FILE)?;
    match method {
        "git.worktree.preview" | "git.worktree.apply" => {
            let raw = if method.ends_with("preview") {
                value
            } else {
                &value["intent"]
            };
            let intent: Intent =
                serde_json::from_value(raw.clone()).map_err(|_| "invalid_request")?;
            if method.ends_with("preview") {
                preview(repo, &cwd, &intent)
            } else {
                apply(repo, &cwd, store, book, value, intent)
            }
        }
        "git.worktree.operation" => {
            let entry = book
                .rows
                .get(&identity(value, "operationId")?)
                .ok_or("worktree_not_found")?;
            if entry.preview["source"] != json!(cwd) {
                return Err("path_denied".into());
            }
            let valid = entry.verify(repo, &cwd).is_ok();
            Ok(
                json!({"phase":entry.phase,"preview":entry.preview,"result":valid.then(||entry.result())}),
            )
        }
        _ => results::request(repo, &cwd, store, book, method, value),
    }
}

pub(super) fn list(
    repo: &Repository,
    project: &Project,
    store: &store::Store,
    rows: &mut Value,
) -> Result<(), String> {
    let book: Book = store.load_existing(FILE)?;
    let cwd = project.root().canonicalize().map_err(io)?;
    rows["repository"] = json!(digest(repo.common.as_os_str().as_encoded_bytes()));
    let mut pending = vec![];
    for (id, entry) in book.rows {
        if entry.preview["source"] != json!(cwd) || entry.phase == "removed" {
            continue;
        }
        if entry.verify(repo, &cwd).is_err() {
            pending
                .push(json!({"operationId":id,"path":entry.preview["path"],"phase":entry.phase}));
            continue;
        }
        if let Some(row) = rows["trees"]
            .as_array_mut()
            .and_then(|r| r.iter_mut().find(|r| r["path"] == entry.preview["path"]))
        {
            row["task"] = entry.result();
        }
    }
    rows["unresolved"] = json!(pending);
    Ok(())
}
