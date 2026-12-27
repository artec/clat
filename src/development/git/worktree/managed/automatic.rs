//! A source grant can only create local HEAD copies. Manual entries never age out.
use super::*;

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct Policy {
    enabled: bool,
    cleanup: bool,
    keep: usize,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            enabled: false,
            cleanup: true,
            keep: 15,
        }
    }
}

fn candidates<'a>(book: &'a Book, policy: &Policy, key: &str) -> Vec<&'a Entry> {
    if !policy.enabled || !policy.cleanup {
        return vec![];
    }
    let mut rows: Vec<_> = book
        .rows
        .values()
        .filter(|e| {
            e.automatic.is_some() && e.preview["sourceStamp"] == key && e.phase == "created"
        })
        .collect();
    rows.sort_by_key(|e| e.automatic);
    rows.truncate(rows.len().saturating_sub(policy.keep));
    rows.retain(|e| !e.protected && e.results.values().all(|result| result["done"] == true));
    rows
}

fn create(
    repo: &Repository,
    cwd: &Path,
    store: &store::Store,
    book: Book,
    value: &Value,
) -> Result<Value, String> {
    let id = identity(value, "operationId")?;
    let intent = Intent {
        action: "managed".into(),
        operation_id: id.clone(),
        client_message_id: text(value, "clientMessageId")?.to_owned(),
        carry: false,
        base: None,
        source_session: None,
        source_boundary: None,
    };
    if let Some(entry) = book.rows.get(&id) {
        if entry.automatic.is_none() || fingerprint(&entry.intent)? != fingerprint(&intent)? {
            return Err("operation_conflict".into());
        }
        let mut result = entry.resolve(repo, cwd, store)?;
        result["fresh"] = json!(false);
        return Ok(result);
    }
    let seq = book
        .rows
        .values()
        .filter_map(|e| e.automatic)
        .max()
        .unwrap_or(0)
        .checked_add(1)
        .ok_or("invalid_state")?;
    let view = preview(repo, cwd, &intent)?;
    let args = json!({"operationId":id,"confirmation":view["confirmation"]});
    let mut result = apply(repo, cwd, store, book, &args, intent, Some(seq))?;
    result["fresh"] = json!(true);
    Ok(result)
}

pub(super) fn request(
    repo: &Repository,
    cwd: &Path,
    store: &store::Store,
    mut book: Book,
    method: &str,
    value: &Value,
) -> Result<Value, String> {
    if repo.source.root() != cwd || check_managed_target(&store.root_ancestor(), cwd)? {
        return Err("path_denied".into());
    }
    let key = source_stamp(repo, cwd)?;
    let policy = book.policies.get(&key).cloned().unwrap_or_default();
    match method {
        "git.worktree.auto.policy" => Ok(json!(policy)),
        "git.worktree.auto.set" => {
            let mut patch = value.clone();
            if let Some(expected) = patch.as_object_mut().and_then(|obj| obj.remove("expected"))
                && expected != json!(policy)
            {
                return Err("git_changed".into());
            }
            let next: Policy = serde_json::from_value(patch).map_err(|_| "invalid_request")?;
            if next.keep > 100 {
                return Err("invalid_request".into());
            }
            book.policies.insert(key, next.clone());
            store.save(FILE, &book)?;
            Ok(json!(next))
        }
        "git.worktree.auto.retry"
            if policy.enabled && book.rows.contains_key(&identity(value, "operationId")?) =>
        {
            create(repo, cwd, store, book, value)
        }
        "git.worktree.auto.create" if policy.enabled => create(repo, cwd, store, book, value),
        "git.worktree.auto.candidates" => Ok(json!(
            candidates(&book, &policy, &key)
                .iter()
                .map(|entry| entry.result())
                .collect::<Vec<_>>()
        )),
        "git.worktree.auto.remove" if value["action"] == "cleanup" => {
            let id = identity(value, "operationId")?;
            if !candidates(&book, &policy, &key)
                .iter()
                .any(|e| e.intent.operation_id == id)
            {
                return Err("worktree_remove_denied".into());
            }
            results::request(repo, cwd, store, book, method, value)
        }
        _ => Err("invalid_request".into()),
    }
}
