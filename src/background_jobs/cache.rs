//! 按会话头身份与精确 LogRevision 校验的后台任务衍生缓存。
//! 该缓存完全可丢弃：缺失、损坏或版本/修订号不匹配时一律回退到权威日志扫描。

use super::JobView;
use crate::session::{header::SessionHeader, key::SessionKey, root_dir::SessionRootDir};
use cap_std::fs::{Dir, OpenOptions};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::path::Path;

const CACHE_DIR: &str = "background-jobs";
const CACHE_VERSION: u32 = 1;
const MAX_CACHED_SESSIONS: usize = 65_536;
const MAX_CACHE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct JobsCache {
    version: u32,
    sessions: BTreeMap<String, CachedSessionJobs>,
}

impl Default for JobsCache {
    fn default() -> Self {
        Self {
            version: CACHE_VERSION,
            sessions: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CachedSessionJobs {
    created_at: i64,
    cwd: Option<String>,
    revision: String,
    rows: Vec<JobView>,
}

impl JobsCache {
    pub(super) fn get(
        &self,
        key: &SessionKey,
        header: &SessionHeader,
        revision: &str,
    ) -> Option<&[JobView]> {
        let entry = self.sessions.get(key.id.as_str())?;
        if entry.revision != revision
            || entry.created_at != header.created_at
            || entry.cwd != header.cwd
        {
            return None;
        }
        if entry.rows.iter().any(|row| {
            row.id.is_empty() || row.session != key.id.as_str() || row.finished_at.is_none()
        }) {
            return None;
        }
        Some(&entry.rows)
    }

    pub(super) fn insert(
        &mut self,
        key: &SessionKey,
        header: &SessionHeader,
        revision: String,
        rows: Vec<JobView>,
    ) {
        self.sessions.insert(
            key.id.as_str().to_owned(),
            CachedSessionJobs {
                created_at: header.created_at,
                cwd: header.cwd.clone(),
                revision,
                rows,
            },
        );
    }

    pub(super) fn len(&self) -> usize {
        self.sessions.len()
    }
}

/// 读取项目级后台任务衍生缓存；任何 I/O、符号链接、超限或畸形均按未命中降级。
pub(super) fn load(storage_root: &Path, bucket: &str) -> JobsCache {
    load_inner(storage_root, bucket).unwrap_or_default()
}

fn load_inner(storage_root: &Path, bucket: &str) -> Option<JobsCache> {
    let root = Dir::open_ambient_dir(storage_root, cap_std::ambient_authority()).ok()?;
    let dir = SessionRootDir::open_child(&root, Path::new(CACHE_DIR)).ok()?;
    let name = cache_file_name(bucket)?;
    let file = open_regular_nofollow(&dir, &name).ok()?;
    if file.metadata().ok()?.len() as usize > MAX_CACHE_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    file.take((MAX_CACHE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_CACHE_BYTES {
        return None;
    }
    let cache: JobsCache = serde_json::from_slice(&bytes).ok()?;
    if cache.version != CACHE_VERSION || cache.sessions.len() > MAX_CACHED_SESSIONS {
        return None;
    }
    Some(cache)
}

/// 原子写回项目级后台任务衍生缓存（仅在已挂载恢复路径调用，写失败不影响正确性）。
pub(super) fn save(storage_root: &Path, bucket: &str, cache: &JobsCache) -> io::Result<()> {
    let Some(name) = cache_file_name(bucket) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid cache bucket",
        ));
    };
    let root = Dir::open_ambient_dir(storage_root, cap_std::ambient_authority())?;
    match root.create_dir(CACHE_DIR) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let dir = SessionRootDir::open_child(&root, Path::new(CACHE_DIR))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        dir.set_permissions(
            ".",
            cap_std::fs::Permissions::from_std(std::fs::Permissions::from_mode(0o700)),
        )?;
    }
    let body = serde_json::to_vec(cache).map_err(io::Error::other)?;
    if body.len() > MAX_CACHE_BYTES {
        return Ok(());
    }
    let temp = format!("{bucket}.{}.tmp", uuid::Uuid::new_v4().simple());
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    {
        let mut file = dir.open_with(&temp, &options)?;
        file.write_all(&body)?;
        file.sync_all()?;
    }
    if let Err(error) = dir.rename(&temp, &dir, &name) {
        let _ = dir.remove_file(&temp);
        return Err(error);
    }
    crate::session::root_dir::sync_dir(&dir)?;
    Ok(())
}

fn cache_file_name(bucket: &str) -> Option<String> {
    if bucket.is_empty() || bucket == "." || bucket == ".." || bucket.contains(['/', '\\', '\0']) {
        return None;
    }
    Some(format!("{bucket}.json"))
}

fn open_regular_nofollow(dir: &Dir, name: &str) -> io::Result<cap_std::fs::File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use cap_std::fs::OpenOptionsExt as _;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = dir.open_with(name, &options)?;
    if !file.metadata()?.is_file() || file.metadata()?.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "jobs cache must be a regular file",
        ));
    }
    Ok(file)
}
