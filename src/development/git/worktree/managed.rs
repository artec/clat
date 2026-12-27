//! Versioned outside worktrees.json so an older branch-only writer cannot
//! discard ownership or interpret a detached tree as one it may remove.
use super::*;

mod automatic;
mod results;
#[cfg(test)]
pub(super) use results::FAULT;
const FILE: &str = "managed-v1.json";

#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Book {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    policies: BTreeMap<String, automatic::Policy>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    automatic: Option<u64>,
    intent: Intent,
    preview: Value,
    child: String,
    marker: String,
    target_stamp: Option<String>,
    baseline: BTreeMap<PathBuf, String>,
    #[serde(default)]
    staged: Option<String>,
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
    file_identity(&m)
}

fn file_identity(m: &std::fs::Metadata) -> Result<String, String> {
    if m.file_type().is_symlink() {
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

const TARGET_FILE: &str = "managed-target-v1.json";

#[derive(Serialize, Deserialize, PartialEq)]
struct Target {
    path: PathBuf,
    admin: PathBuf,
    marker: String,
    stamp: String,
    git_file: String,
}

fn target_store(private: &Path, cwd: &Path) -> store::Store {
    store::Store::new(
        private
            .join("worktree-targets")
            .join(digest(cwd.as_os_str().as_encoded_bytes())),
    )
}

fn identity_file(path: &Path, name: &str) -> Result<String, String> {
    let dir = cap_std::fs::Dir::open_ambient_dir(path, cap_std::ambient_authority()).map_err(io)?;
    crate::private_fs::read_private_text(&dir, name, 16384)?.ok_or("worktree_not_found".into())
}

fn local_stamp(path: &Path, cwd: &Path, admin: &Path) -> Result<String, String> {
    // Keep the version-one book fingerprint stable across upgrades.
    fingerprint(&(stamp(path)?, stamp(cwd)?, stamp(admin)?, admin))
}

fn git_link_identity(path: &Path) -> Result<String, String> {
    let dotgit = path.join(".git").symlink_metadata().map_err(io)?;
    if !dotgit.is_file() {
        return Err("path_denied".into());
    }
    fingerprint(&(file_identity(&dotgit)?, identity_file(path, ".git")?))
}

// An ordinary session.open after restart must enforce exactly the same
// identity as the first task route. No source application or Git subprocess.
pub(crate) fn check_managed_target(private: &Path, cwd: &Path) -> Result<bool, String> {
    let guard: Option<Target> = target_store(private, cwd).load_existing_probe(TARGET_FILE)?;
    let Some(t) = guard else { return Ok(false) };
    if !cwd.starts_with(&t.path)
        || local_stamp(&t.path, cwd, &t.admin)? != t.stamp
        || git_link_identity(&t.path)? != t.git_file
        || identity_file(&t.admin, "clat-worktree-id")? != t.marker
    {
        return Err("git_changed".into());
    }
    Ok(true)
}

fn target_identity(repo: &Repository, entry: &Entry) -> Result<Target, String> {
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
    Ok(Target {
        path: path.to_owned(),
        stamp: local_stamp(path, cwd, &admin)?,
        admin,
        marker: entry.marker.clone(),
        git_file: git_link_identity(path)?,
    })
}

impl Entry {
    fn verified_target(&self, repo: &Repository, cwd: &Path) -> Result<Target, String> {
        if self.phase != "created" || self.preview["sourceStamp"] != source_stamp(repo, cwd)? {
            return Err("git_changed".into());
        }
        let target = target_identity(repo, self)?;
        if self.target_stamp.as_deref() != Some(&target.stamp) {
            return Err("git_changed".into());
        }
        Ok(target)
    }

    fn verify(&self, repo: &Repository, cwd: &Path, store: &store::Store) -> Result<(), String> {
        let target = self.verified_target(repo, cwd)?;
        let guard: Option<Target> =
            target_store(&store.root_ancestor(), paths(self)?.1).load_existing(TARGET_FILE)?;
        if guard.is_some_and(|saved| saved != target) {
            return Err("git_changed".into());
        }
        Ok(())
    }

    // Earlier v1 worktrees only have the source book. Backfill the private
    // identity on verified lookup, never replace a conflicting target guard.
    fn resolve(
        &self,
        repo: &Repository,
        cwd: &Path,
        store: &store::Store,
    ) -> Result<Value, String> {
        let target = self.verified_target(repo, cwd)?;
        let private = store.root_ancestor();
        let (_, root) = paths(self)?;
        if !check_managed_target(&private, root)? {
            target_store(&private, root).save(TARGET_FILE, &target)?;
        }
        Ok(self.result())
    }

    fn result(&self) -> Value {
        json!({"action":"managed","operationId":self.intent.operation_id,
            "child":self.child,"clientMessageId":self.intent.client_message_id,
            "path":self.preview["path"],"cwd":self.preview["cwd"],"head":self.preview["head"],
            "sourceSession":self.intent.source_session,"sourceBoundary":self.intent.source_boundary,
            "branch":null,"protected":self.protected,"automatic":self.automatic.is_some()})
    }
}

fn preview(repo: &Repository, cwd: &Path, intent: &Intent) -> Result<Value, String> {
    let id = &intent.operation_id;
    if !uuid::Uuid::parse_str(id).is_ok_and(|v| v.to_string() == *id)
        || intent.client_message_id.trim().is_empty()
        || intent.client_message_id.len() > 200
        || intent.source_session.is_some() != intent.source_boundary.is_some()
        || intent
            .source_boundary
            .as_deref()
            .is_some_and(|s| s.len() != 64 || !s.bytes().all(|c| c.is_ascii_hexdigit()))
        || intent.source_session.as_deref().is_some_and(|s| {
            s.trim().is_empty() || s.contains(['/', '\\']) || s == "." || s == ".."
        })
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
    if !relative.as_os_str().is_empty() {
        let name = relative.to_str().ok_or("git_encoding")?;
        let changes = snapshot.hashes();
        let added = intent.carry
            && changes
                .iter()
                .any(|(p, v)| p.starts_with(relative) && p != relative && v != "deleted");
        let mut survives = false;
        for item in git(
            &repo.source,
            ["ls-tree", "-r", "-z", "--name-only", &head, "--", name],
        )?
        .split(|b| *b == 0)
        .filter(|s| !s.is_empty())
        {
            let file = Path::new(std::str::from_utf8(item).map_err(|_| "git_encoding")?);
            if file != relative
                && (!intent.carry || changes.get(file).is_none_or(|s| s != "deleted"))
            {
                survives = true;
                break;
            }
        }
        if !survives && !added {
            return Err("path_denied".into());
        }
    }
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
    entry.staged = Some(baseline.staged_digest());
    let identity = target_identity(repo, entry)?;
    target_store(&store.root_ancestor(), paths(entry)?.1).save(TARGET_FILE, &identity)?;
    entry.target_stamp = Some(identity.stamp);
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
    automatic: Option<u64>,
) -> Result<Value, String> {
    let id = identity(value, "operationId")?;
    let confirmation = text(value, "confirmation")?;
    if id != intent.operation_id {
        return Err("operation_conflict".into());
    }
    if let Some(entry) = book.rows.get(&id) {
        if automatic.is_some() != entry.automatic.is_some()
            || fingerprint(&entry.intent)? != fingerprint(&intent)?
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
        return entry.resolve(repo, cwd, store);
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
            automatic,
            intent,
            preview: view,
            marker: uuid::Uuid::new_v4().to_string(),
            child: uuid::Uuid::new_v4().to_string(),
            target_stamp: None,
            baseline: BTreeMap::new(),
            staged: None,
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
                apply(repo, &cwd, store, book, value, intent, None)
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
            let result = entry.resolve(repo, &cwd, store).ok();
            Ok(json!({"phase":entry.phase,"preview":entry.preview,"result":result}))
        }
        m if m.starts_with("git.worktree.auto.") => {
            automatic::request(repo, &cwd, store, book, m, value)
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
        if entry.verify(repo, &cwd, store).is_err() {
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
