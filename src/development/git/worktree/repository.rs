use super::*;

#[derive(Clone, Debug, Default, Serialize)]
pub(super) struct Tree {
    pub(super) path: PathBuf,
    pub(super) head: String,
    pub(super) branch: Option<String>,
    pub(super) locked: bool,
    pub(super) missing: bool,
    pub(super) bare: bool,
}

pub(super) struct Repository {
    pub(super) source: Project,
    pub(super) common: PathBuf,
    pub(super) trees: Vec<Tree>,
}

impl Repository {
    pub(super) fn open(project: &Project) -> Result<Self, String> {
        let root = git_text(project, &["rev-parse", "--show-toplevel"]).map_err(|reason| {
            if reason.starts_with("git_failed:fatal: not a git repository") {
                "git_repository_missing".into()
            } else {
                reason
            }
        })?;
        let source = Project::new(Path::new(&root).canonicalize().map_err(io)?);
        let common = git_text(
            &source,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )?;
        let common = Path::new(&common).canonicalize().map_err(io)?;
        let bytes = git(&source, ["worktree", "list", "--porcelain", "-z"])?;
        let mut trees = Vec::new();
        for field in bytes.split(|b| *b == 0) {
            let field = std::str::from_utf8(field).map_err(|_| "git_encoding")?;
            if let Some(path) = field.strip_prefix("worktree ") {
                let path = PathBuf::from(path);
                let canonical = path.canonicalize();
                trees.push(Tree {
                    missing: canonical.is_err(),
                    path: canonical.unwrap_or(path),
                    ..Tree::default()
                });
                continue;
            }
            let Some(tree) = trees.last_mut() else {
                continue;
            };
            if let Some(head) = field.strip_prefix("HEAD ") {
                tree.head = head.to_owned();
            } else if let Some(branch) = field.strip_prefix("branch refs/heads/") {
                tree.branch = Some(branch.to_owned());
            } else if field == "locked" || field.starts_with("locked ") {
                tree.locked = true;
            } else if field == "bare" {
                tree.bare = true;
            }
        }
        Ok(Self {
            source,
            common,
            trees,
        })
    }

    pub(super) fn list(&self, registry: &Registry) -> Result<Value, String> {
        let mut rows = Vec::new();
        for (index, tree) in self.trees.iter().enumerate() {
            let status = (!tree.missing && !tree.bare)
                .then(|| {
                    git(
                        &Project::new(&tree.path),
                        ["status", "--porcelain=v1", "-z"],
                    )
                })
                .transpose();
            let dirty = status.ok().flatten().map(|bytes| !bytes.is_empty());
            let mut row = serde_json::to_value(tree).map_err(|_| "invalid_state")?;
            row["main"] = json!(index == 0);
            row["current"] = json!(tree.path == self.source.root());
            row["managed"] =
                json!(
                    registry
                        .records
                        .get(&tree.path)
                        .is_some_and(|record| !record.removed
                            && self.identity_matches(&tree.path, &record.owner))
                );
            row["removed"] = json!(false);
            row["dirty"] = json!(dirty);
            rows.push(row);
        }
        for (path, saved) in &registry.records {
            if saved.removed {
                rows.push(json!({
                    "path":path,"head":saved.head,"branch":saved.branch,"removed":true,
                    "missing":true,"managed":true,"current":false,"main":false,
                    "locked":false,"bare":false,"dirty":null
                }));
            }
        }
        rows.sort_by_key(|row| {
            if row["current"] == true {
                0
            } else if row["main"] == true {
                1
            } else if row["missing"] == true || row["removed"] == true {
                3
            } else {
                2
            }
        });
        Ok(json!({"trees":rows,"current":self.source.root()}))
    }

    pub(super) fn resolve(&self, reference: &str) -> Result<String, String> {
        git_text(
            &self.source,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{reference}^{{commit}}"),
            ],
        )
    }

    pub(super) fn validate_branch(&self, branch: &str) -> Result<(), String> {
        if branch.is_empty()
            || branch.starts_with('-')
            || branch.starts_with('@')
            || git(
                &self.source,
                ["check-ref-format", &format!("refs/heads/{branch}")],
            )
            .is_err()
        {
            return Err("worktree_branch".into());
        }
        Ok(())
    }

    pub(super) fn check_destination(&self, requested: &Path) -> Result<PathBuf, String> {
        if !requested.is_absolute() {
            return Err("path_denied".into());
        }
        let mut existing = requested;
        while !existing.exists() {
            if existing.symlink_metadata().is_ok() {
                return Err("path_denied".into());
            }
            existing = existing.parent().ok_or("path_denied")?;
        }
        let suffix = requested
            .strip_prefix(existing)
            .map_err(|_| "path_denied")?;
        if suffix.as_os_str().is_empty()
            || suffix
                .components()
                .any(|p| !matches!(p, Component::Normal(_)))
        {
            return Err("worktree_path_occupied".into());
        }
        let path = existing.canonicalize().map_err(io)?.join(suffix);
        if path.starts_with(&self.common) || self.trees.iter().any(|t| path.starts_with(&t.path)) {
            return Err("path_denied".into());
        }
        Ok(path)
    }

    pub(super) fn default_destination(&self, name: &str) -> Result<PathBuf, String> {
        let main = &self.trees.first().ok_or("git_repository_missing")?.path;
        let parent = main.parent().ok_or("path_denied")?;
        let directory = main.file_name().ok_or("path_denied")?.to_string_lossy();
        Ok(parent.join(format!("{directory}-worktrees")).join(name))
    }

    fn git_admin_dir(&self, path: &Path) -> Result<cap_std::fs::Dir, String> {
        let project = Project::new(path);
        let root = git_text(&project, &["rev-parse", "--show-toplevel"])?;
        if Path::new(&root).canonicalize().map_err(io)? != path {
            return Err("path_denied".into());
        }
        let git = git_text(&project, &["rev-parse", "--absolute-git-dir"])?;
        let admin = Path::new(&git).canonicalize().map_err(io)?;
        if admin.parent() != Some(self.common.join("worktrees").as_path()) {
            return Err("path_denied".into());
        }
        cap_std::fs::Dir::open_ambient_dir(admin, cap_std::ambient_authority()).map_err(io)
    }

    pub(super) fn write_identity(&self, path: &Path, id: &str) -> Result<(), String> {
        let admin = self.git_admin_dir(path)?;
        crate::private_fs::write_text_new_atomic_in_dir(&admin, "clat-worktree-id", id)
    }

    pub(super) fn identity_matches(&self, path: &Path, id: &str) -> bool {
        self.git_admin_dir(path)
            .and_then(|admin| crate::private_fs::read_private_text(&admin, "clat-worktree-id", 200))
            .is_ok_and(|value| value.as_deref() == Some(id))
    }

    pub(super) fn reachable(&self, commit: &str) -> Result<(), String> {
        let refs = git_text(
            &self.source,
            &[
                "for-each-ref",
                "--format=%(refname)",
                "--contains",
                commit,
                "refs/heads",
                "refs/tags",
            ],
        )?;
        if refs.is_empty() {
            Err("worktree_unreachable".into())
        } else {
            Ok(())
        }
    }
}
