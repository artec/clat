use super::*;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Intent {
    Create {
        name: String,
        base: Option<String>,
        branch: Option<String>,
        path: Option<PathBuf>,
        #[serde(default)]
        existing_branch: bool,
        #[serde(default)]
        carry: bool,
    },
    Remove {
        path: PathBuf,
    },
    Restore {
        path: PathBuf,
        branch: Option<String>,
        #[serde(default)]
        at_removed_head: bool,
        #[serde(default)]
        accept_branch_tip: bool,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Record {
    pub(super) head: String,
    pub(super) branch: Option<String>,
    pub(super) removed: bool,
    pub(super) owner: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Receipt {
    request: String,
    preview: Preview,
    result: Option<Value>,
}

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Registry {
    pub(super) records: BTreeMap<PathBuf, Record>,
    receipts: BTreeMap<String, Receipt>,
}

impl Registry {
    pub(super) fn operation(&self, id: &str) -> Result<Value, String> {
        match self.receipts.get(id) {
            Some(receipt) => Ok(json!({"preview":receipt.preview,"result":receipt.result})),
            None => Ok(json!({})),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Preview {
    action: String,
    path: PathBuf,
    head: String,
    branch: Option<String>,
    new_branch: bool,
    removed_head: Option<String>,
    carry_signature: Option<String>,
    files: Vec<PathBuf>,
    confirmation: String,
}

impl Repository {
    pub(super) fn preview(&self, registry: &Registry, intent: Intent) -> Result<Preview, String> {
        let mut preview = match intent {
            Intent::Create {
                name,
                base,
                branch,
                path,
                existing_branch,
                carry,
            } => {
                let mut preview =
                    self.preview_creation(&name, base, branch, path, existing_branch)?;
                if registry
                    .records
                    .get(&preview.path)
                    .is_some_and(|record| record.removed)
                {
                    return Err("worktree_path_reserved".into());
                }
                if carry {
                    let snapshot = carry::Snapshot::capture(&self.source, &preview.head)?;
                    preview.files = snapshot
                        .paths()
                        .into_iter()
                        .map(Path::to_path_buf)
                        .collect();
                    preview.carry_signature = Some(snapshot.signature);
                }
                preview
            }
            Intent::Remove { path } => self.preview_removal(registry, &path)?,
            Intent::Restore {
                path,
                branch,
                at_removed_head,
                accept_branch_tip,
            } => {
                self.preview_restore(registry, &path, branch, at_removed_head, accept_branch_tip)?
            }
        };
        preview.confirmation = digest(&serde_json::to_vec(&preview).map_err(|_| "invalid_state")?);
        Ok(preview)
    }

    fn preview_creation(
        &self,
        name: &str,
        base: Option<String>,
        branch: Option<String>,
        path: Option<PathBuf>,
        existing_branch: bool,
    ) -> Result<Preview, String> {
        if name.is_empty()
            || name.len() > 80
            || !name.as_bytes()[0].is_ascii_alphanumeric()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            || name.ends_with('.')
        {
            return Err("worktree_name".into());
        }
        let branch = branch.unwrap_or_else(|| format!("clat/{name}"));
        self.validate_branch(&branch)?;
        let requested = match path {
            Some(path) => path,
            None => self.default_destination(name)?,
        };
        let path = self.check_destination(&requested)?;
        self.check_branch_availability(&branch, existing_branch)?;
        let head = if existing_branch {
            self.resolve(&format!("refs/heads/{branch}"))?
        } else {
            self.resolve(base.as_deref().unwrap_or("HEAD"))?
        };
        Ok(Preview::new(
            "create",
            path,
            head,
            Some(branch),
            !existing_branch,
        ))
    }

    pub(super) fn check_branch_availability(
        &self,
        branch: &str,
        existing: bool,
    ) -> Result<(), String> {
        if let Some(tree) = self
            .trees
            .iter()
            .find(|t| t.branch.as_deref() == Some(branch))
        {
            return Err(format!("worktree_branch_in_use:{}", tree.path.display()));
        }
        let found = self.resolve(&format!("refs/heads/{branch}")).is_ok();
        if found != existing {
            return Err(if found {
                "worktree_branch_exists"
            } else {
                "worktree_branch_missing"
            }
            .into());
        }
        Ok(())
    }

    fn preview_removal(&self, registry: &Registry, path: &Path) -> Result<Preview, String> {
        let path = path.canonicalize().map_err(io)?;
        let tree = self
            .trees
            .iter()
            .skip(1)
            .find(|t| t.path == path)
            .ok_or("worktree_not_found")?;
        if tree.locked
            || path == self.source.root()
            || tree.bare
            || !registry
                .records
                .get(&path)
                .is_some_and(|r| !r.removed && self.identity_matches(&path, &r.owner))
        {
            return Err("worktree_remove_denied".into());
        }
        let target = Project::new(&path);
        carry::index_entries(&target).map_err(|_| "worktree_remove_index")?;
        let status = git(
            &target,
            [
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=all",
                "--ignored=matching",
                "--ignore-submodules=none",
            ],
        )?;
        if !status.is_empty() {
            return Err("worktree_dirty".into());
        }
        self.reachable(&tree.head)?;
        Ok(Preview::new(
            "remove",
            path,
            tree.head.clone(),
            tree.branch.clone(),
            false,
        ))
    }

    fn preview_restore(
        &self,
        registry: &Registry,
        path: &Path,
        branch: Option<String>,
        at_removed_head: bool,
        accept_branch_tip: bool,
    ) -> Result<Preview, String> {
        let record = registry
            .records
            .get(path)
            .filter(|r| r.removed)
            .ok_or("worktree_not_found")?;
        if (at_removed_head && accept_branch_tip) || (!at_removed_head && branch.is_some()) {
            return Err("worktree_restore_options".into());
        }
        let path = self.check_destination(path)?;
        let (branch, head, new_branch) = if at_removed_head {
            if self.resolve(&removal_ref(&record.owner)).as_deref() != Ok(record.head.as_str()) {
                return Err("worktree_unreachable".into());
            }
            let branch = branch.ok_or("worktree_restore_new_branch")?;
            self.validate_branch(&branch)?;
            self.check_branch_availability(&branch, false)?;
            (branch, record.head.clone(), true)
        } else {
            let branch = record.branch.clone().ok_or("worktree_restore_new_branch")?;
            self.check_branch_availability(&branch, true)?;
            let head = self.resolve(&format!("refs/heads/{branch}"))?;
            if head != record.head && !accept_branch_tip {
                return Err(format!("worktree_restore_changed:{}:{head}", record.head));
            }
            (branch, head, false)
        };
        let mut preview = Preview::new("restore", path, head, Some(branch), new_branch);
        preview.removed_head = Some(record.head.clone());
        Ok(preview)
    }

    fn preserve_removed_head(&self, id: &str, head: &str) -> Result<(), String> {
        let reference = removal_ref(id);
        if self.resolve(&reference).as_deref() != Ok(head) {
            git(
                &self.source,
                [
                    "update-ref",
                    "--no-deref",
                    &reference,
                    head,
                    &"0".repeat(head.len()),
                ],
            )?;
        }
        Ok(())
    }
}

fn removal_ref(id: &str) -> String {
    format!("refs/clat/worktree-removed/{}", digest(id.as_bytes()))
}

impl Preview {
    fn new(
        action: &str,
        path: PathBuf,
        head: String,
        branch: Option<String>,
        new_branch: bool,
    ) -> Self {
        Self {
            action: action.into(),
            path,
            head,
            branch,
            new_branch,
            removed_head: None,
            carry_signature: None,
            files: Vec::new(),
            confirmation: String::new(),
        }
    }
}

impl Repository {
    pub(super) fn apply(
        &self,
        store: &store::Store,
        registry: &mut Registry,
        id: String,
        intent: Intent,
        confirmation: &str,
    ) -> Result<Value, String> {
        let request = digest(
            &serde_json::to_vec(&(intent.clone(), confirmation)).map_err(|_| "invalid_state")?,
        );
        if let Some(result) = self.reconcile_pending(store, registry, &id, &intent, &request)? {
            return Ok(result);
        }
        let preview = self.preview(registry, intent)?;
        if preview.confirmation != confirmation {
            return Err("git_changed".into());
        }
        let private_root = store.root_ancestor();
        let private_root = private_root.canonicalize().unwrap_or(private_root);
        if preview.path.starts_with(private_root) {
            return Err("path_denied".into());
        }
        registry.receipts.insert(
            id.clone(),
            Receipt {
                request,
                preview: preview.clone(),
                result: None,
            },
        );
        store.save(STATE_FILE, registry)?;
        self.apply_change(store, &preview, &id)?;
        record_completion(store, registry, &id, preview)
    }

    fn reconcile_pending(
        &self,
        store: &store::Store,
        registry: &mut Registry,
        id: &str,
        intent: &Intent,
        request: &str,
    ) -> Result<Option<Value>, String> {
        let Some(receipt) = registry.receipts.get(id).cloned() else {
            return Ok(None);
        };
        if receipt.request != request {
            return Err("operation_conflict".into());
        }
        if receipt.result.is_some() {
            return Ok(receipt.result);
        }
        let preview = receipt.preview;
        let complete = if preview.action == "remove" {
            preview
                .path
                .symlink_metadata()
                .is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound)
                && !self.trees.iter().any(|tree| tree.path == preview.path)
        } else {
            self.identity_matches(&preview.path, id)
        };
        if complete {
            return record_completion(store, registry, id, preview).map(Some);
        }
        // If the reviewed preconditions still hold, no visible Git step
        // took effect. Reuse the same receipt and retry the operation.
        if !self
            .preview(registry, intent.clone())
            .is_ok_and(|current| current.confirmation == preview.confirmation)
        {
            return Err(format!(
                "worktree_operation_pending:{}",
                preview.path.display()
            ));
        }
        Ok(None)
    }

    fn apply_change(
        &self,
        store: &store::Store,
        preview: &Preview,
        id: &str,
    ) -> Result<(), String> {
        if preview.action == "remove" {
            self.preserve_removed_head(id, &preview.head)?;
            git(
                &self.source,
                [
                    OsString::from("worktree"),
                    OsString::from("remove"),
                    OsString::from("--"),
                    command::path_argument(&preview.path),
                ],
            )?;
            return Ok(());
        }
        let carry = preview
            .carry_signature
            .as_ref()
            .map(|signature| {
                let snapshot = carry::Snapshot::capture(&self.source, &preview.head)?;
                if &snapshot.signature != signature {
                    return Err(String::from("git_changed"));
                }
                Ok(snapshot)
            })
            .transpose()?;
        self.create_tree(preview)?;
        if let Some(snapshot) = carry {
            let target = Project::new(&preview.path);
            snapshot.apply(&target, store)?;
            if carry::Snapshot::capture(&target, &preview.head)?.signature != snapshot.signature
                || carry::Snapshot::capture(&self.source, &preview.head)?.signature
                    != snapshot.signature
            {
                return Err("git_changed".into());
            }
        }
        self.write_identity(&preview.path, id)
    }

    pub(super) fn create_detached(&self, path: &Path, head: &str) -> Result<(), String> {
        let preview = Preview::new("managed", path.to_owned(), head.into(), None, false);
        self.create_tree(&preview)
    }

    fn create_tree(&self, preview: &Preview) -> Result<(), String> {
        let branch = match (preview.action.as_str(), preview.branch.as_deref()) {
            ("managed", None) => preview.head.as_str(),
            (_, Some(branch)) => branch,
            _ => return Err("worktree_branch".into()),
        };
        let mut args: Vec<OsString> = ["worktree", "add", "--no-checkout"]
            .into_iter()
            .map(Into::into)
            .collect();
        if preview.action == "managed" {
            args.push("--detach".into());
        } else if preview.new_branch {
            args.extend(["--no-track".into(), "-b".into(), branch.into()]);
        }
        args.extend([
            "--".into(),
            command::path_argument(&preview.path),
            if preview.new_branch {
                &preview.head
            } else {
                branch
            }
            .into(),
        ]);
        git(&self.source, args)?;
        let linked = Repository::open(&Project::new(&preview.path))?;
        let actual = linked.resolve("HEAD")?;
        if linked.common != self.common || actual != preview.head {
            return Err("git_changed".into());
        }
        git(&linked.source, ["read-tree", "-m", "-u", &preview.head])?;
        // racy-git（2026-12-29 mc_managed_drift 案）：read-tree 刚检出时
        // index 条目时间戳与文件时间戳同刻，后续 git diff 会保守报告
        // 未落定的条目为已修改——满载下时间戳窗口被拉开即误报
        // git_changed。refresh 落定 index 的 stat 信息；失败仅意味着
        // 存在真实变更，由后续基线快照如实捕获。
        let _ = git(&linked.source, ["update-index", "--refresh"]);
        Ok(())
    }
}

fn record_completion(
    store: &store::Store,
    registry: &mut Registry,
    id: &str,
    preview: Preview,
) -> Result<Value, String> {
    let result = json!({
        "path":preview.path, "head":preview.head, "branch":preview.branch, "action":preview.action,
    });
    registry.records.insert(
        preview.path,
        Record {
            head: preview.head,
            branch: preview.branch,
            removed: preview.action == "remove",
            owner: id.to_owned(),
        },
    );
    registry.receipts.get_mut(id).ok_or("invalid_state")?.result = Some(result.clone());
    store.save(STATE_FILE, registry)?;
    Ok(result)
}
