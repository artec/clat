use super::*;
use cap_primitives::fs::FollowSymlinks;
use cap_std::fs::{Dir, OpenOptions, Permissions};
use std::collections::BTreeSet;
use std::io::{Read, Write};

const MAX_FILE: u64 = 64 * 1024 * 1024;
const MAX_TOTAL: usize = 256 * 1024 * 1024;

pub(super) struct Snapshot {
    changes: Vec<Change>,
    staged: Vec<u8>,
    pub(super) signature: String,
}

struct Change {
    path: PathBuf,
    content: Option<(Vec<u8>, Permissions)>,
}

impl Snapshot {
    pub(super) fn capture(source: &Project, head: &str) -> Result<Self, String> {
        if git_text(source, &["rev-parse", "HEAD"])? != head {
            return Err("git_changed".into());
        }
        if !git(source, ["ls-files", "-u", "-z"])?.is_empty() {
            return Err("worktree_unmerged".into());
        }
        let before = index_entries(source)?;
        let paths = changed_paths(source)?;
        let staged = git(
            source,
            [
                "diff",
                "--cached",
                "--binary",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                head,
            ],
        )?;
        let root = project_dir(source)?;
        let mut total = staged.len();
        let mut changes = Vec::new();
        let mut fingerprint = Sha256::new();
        fingerprint.update(head);
        fingerprint.update(&before);
        fingerprint.update(&staged);
        for path in paths {
            let content = read_regular(&root, &path)?;
            fingerprint.update(path.as_os_str().as_encoded_bytes());
            fingerprint.update([0]);
            if let Some((bytes, mode)) = &content {
                total = total.saturating_add(bytes.len());
                if total > MAX_TOTAL {
                    return Err("worktree_carry_limit".into());
                }
                fingerprint.update([1]);
                fingerprint.update((bytes.len() as u64).to_le_bytes());
                fingerprint.update(bytes);
                hash_permissions(&mut fingerprint, mode);
            } else {
                fingerprint.update([0]);
            }
            changes.push(Change { path, content });
        }
        if index_entries(source)? != before || git_text(source, &["rev-parse", "HEAD"])? != head {
            return Err("git_changed".into());
        }
        Ok(Self {
            changes,
            staged,
            signature: format!("{:x}", fingerprint.finalize()),
        })
    }

    pub(super) fn staged_digest(&self) -> String {
        digest(&self.staged)
    }

    pub(super) fn hashes(&self) -> BTreeMap<PathBuf, String> {
        self.changes
            .iter()
            .map(|c| {
                let hash = c
                    .content
                    .as_ref()
                    .map(|(bytes, mode)| {
                        let mut h = Sha256::new();
                        h.update(bytes);
                        hash_permissions(&mut h, mode);
                        format!("{:x}", h.finalize())
                    })
                    .unwrap_or_else(|| "deleted".into());
                (c.path.clone(), hash)
            })
            .collect()
    }

    pub(super) fn paths(&self) -> Vec<&Path> {
        self.changes
            .iter()
            .map(|change| change.path.as_path())
            .collect()
    }

    pub(super) fn apply(&self, target: &Project, store: &store::Store) -> Result<(), String> {
        if !self.staged.is_empty() {
            let dir = store.dir()?;
            let file = format!("carry-{}.patch", uuid::Uuid::new_v4());
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use cap_std::fs::OpenOptionsExt as _;
                options.mode(0o600);
            }
            let mut patch = dir.open_with(&file, &options).map_err(io)?;
            let result = patch.write_all(&self.staged).map_err(io);
            drop(patch);
            let result = result.and_then(|()| {
                git(
                    target,
                    [
                        "apply".into(),
                        "--cached".into(),
                        "--whitespace=nowarn".into(),
                        "--".into(),
                        command::path_argument(&store.path(&file)),
                    ],
                )
                .map(|_| ())
            });
            let removed = dir.remove_file(file).map_err(io);
            result.and(removed)?;
        }
        let root = project_dir(target)?;
        for change in self
            .changes
            .iter()
            .filter(|change| change.content.is_none())
        {
            write_change(&root, change)?;
        }
        for change in self
            .changes
            .iter()
            .filter(|change| change.content.is_some())
        {
            write_change(&root, change)?;
        }
        Ok(())
    }
}

pub(super) fn index_entries(source: &Project) -> Result<Vec<u8>, String> {
    let bytes = git(source, ["ls-files", "--stage", "-z"])?;
    for entry in bytes.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        if entry.starts_with(b"160000 ") || entry.starts_with(b"040000 ") {
            return Err("worktree_carry_unsupported".into());
        }
    }
    let flags = git(source, ["ls-files", "-v", "-z"])?;
    if flags
        .split(|b| *b == 0)
        .filter(|s| !s.is_empty())
        .any(|e| !e.starts_with(b"H "))
    {
        return Err("worktree_carry_unsupported".into());
    }
    Ok(bytes)
}

fn changed_paths(source: &Project) -> Result<BTreeSet<PathBuf>, String> {
    let mut paths = BTreeSet::new();
    for args in [
        &[
            "diff",
            "--cached",
            "--name-only",
            "-z",
            "--no-renames",
            "HEAD",
        ][..],
        &["diff", "--name-only", "-z", "--no-renames"][..],
        &["ls-files", "--others", "--exclude-standard", "-z"][..],
    ] {
        let bytes = git(source, args)?;
        for row in bytes.split(|b| *b == 0).filter(|s| !s.is_empty()) {
            let value = std::str::from_utf8(row).map_err(|_| "git_encoding")?;
            let path = relative(value)?;
            if path
                .components()
                .any(|p| p.as_os_str().eq_ignore_ascii_case(".git"))
            {
                return Err("path_denied".into());
            }
            paths.insert(path.to_owned());
        }
    }
    // An intent-to-add entry has no cached diff but appears in the worktree diff.
    let intent = git(
        source,
        [
            "diff",
            "--cached",
            "--name-only",
            "-z",
            "--no-renames",
            "--ita-visible-in-index",
            "HEAD",
        ],
    )?;
    let actual = git(
        source,
        [
            "diff",
            "--cached",
            "--name-only",
            "-z",
            "--no-renames",
            "--ita-invisible-in-index",
            "HEAD",
        ],
    )?;
    if intent != actual {
        return Err("worktree_carry_unsupported".into());
    }
    Ok(paths)
}

pub(super) fn project_dir(project: &Project) -> Result<Dir, String> {
    Dir::open_ambient_dir(project.root(), cap_std::ambient_authority()).map_err(io)
}

pub(super) fn open_parent(root: &Dir, path: &Path, create: bool) -> std::io::Result<Dir> {
    let mut dir = root.try_clone()?;
    for part in path.parent().into_iter().flat_map(Path::components) {
        let name = part.as_os_str();
        let next = cap_primitives::fs::open_dir_nofollow(
            &dir.try_clone()?.into_std_file(),
            Path::new(name),
        );
        dir = match next {
            Ok(file) => Dir::from_std_file(file),
            Err(error) if create && error.kind() == std::io::ErrorKind::NotFound => {
                dir.create_dir(name)?;
                Dir::from_std_file(cap_primitives::fs::open_dir_nofollow(
                    &dir.try_clone()?.into_std_file(),
                    Path::new(name),
                )?)
            }
            Err(error) => return Err(error),
        };
    }
    Ok(dir)
}

pub(super) fn read_regular(
    root: &Dir,
    path: &Path,
) -> Result<Option<(Vec<u8>, Permissions)>, String> {
    let read = || -> std::io::Result<_> {
        let parent = open_parent(root, path, false)?;
        let name = path.file_name().ok_or(std::io::ErrorKind::InvalidInput)?;
        let metadata = parent.symlink_metadata(name)?;
        if !metadata.is_file() || metadata.len() > MAX_FILE {
            return Err(std::io::Error::other("worktree_carry_unsupported"));
        }
        let mut options = OpenOptions::new();
        options.read(true)._cap_fs_ext_follow(FollowSymlinks::No);
        let file = parent.open_with(name, &options)?;
        let mut bytes = Vec::new();
        file.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_FILE {
            return Err(std::io::Error::other("worktree_carry_limit"));
        }
        Ok(Some((bytes, metadata.permissions())))
    };
    match read() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        result => result.map_err(io),
    }
}

fn write_change(root: &Dir, change: &Change) -> Result<(), String> {
    let parent = match open_parent(root, &change.path, change.content.is_some()) {
        Err(error) if change.content.is_none() && error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(());
        }
        result => result.map_err(io)?,
    };
    let name = change.path.file_name().ok_or("path_denied")?;
    match parent.symlink_metadata(name) {
        Ok(meta) if meta.is_file() || meta.is_symlink() => parent.remove_file(name).map_err(io)?,
        Ok(_) => return Err("worktree_path_occupied".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(io(error)),
    }
    if let Some((bytes, mode)) = &change.content {
        let mut file = parent
            .open_with(name, OpenOptions::new().write(true).create_new(true))
            .map_err(io)?;
        file.write_all(bytes).map_err(io)?;
        file.set_permissions(mode.clone()).map_err(io)?;
    }
    Ok(())
}

fn hash_permissions(hasher: &mut Sha256, permissions: &Permissions) {
    #[cfg(unix)]
    {
        use cap_std::fs::PermissionsExt;
        hasher.update(permissions.mode().to_le_bytes());
    }
    #[cfg(not(unix))]
    hasher.update([u8::from(permissions.readonly())]);
}
