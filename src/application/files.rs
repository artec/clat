//! Bounded project-only browser capability; does not inherit ambient tool reads.
use super::TrustedProjectApplication;
use crate::Project;
use crate::project::review::digest;
use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const READ_CAP: usize = 256 * 1024;
#[derive(Clone)]
pub struct FileBrowser {
    project: Project,
    private_storage: PathBuf,
}

impl TrustedProjectApplication {
    pub fn file_browser(&self) -> FileBrowser {
        FileBrowser {
            project: self.project.clone(),
            private_storage: self.host_storage.root().to_path_buf(),
        }
    }
}

impl FileBrowser {
    pub fn list(&self, directory: &str) -> Result<Value, String> {
        if !directory.is_empty() {
            valid_path(directory)?;
        }
        let private = self
            .private_storage
            .canonicalize()
            .map_err(|e| e.to_string())?;
        let target = self
            .project
            .root()
            .join(directory)
            .canonicalize()
            .map_err(|e| e.to_string())?;
        if target.starts_with(&private) {
            return Err("Private CLAT storage is not project file context".into());
        }
        let children = self
            .project
            .directory_snapshot(directory)
            .map_err(|e| e.to_string())?;
        let truncated = children.len() >= 10000;
        let mut entries = children
            .into_iter()
            .filter_map(|(name, is_directory)| {
                let path = if directory.is_empty() {
                    name.clone()
                } else {
                    format!("{directory}/{name}")
                };
                if valid_path(&path).is_err()
                    || self
                        .project
                        .root()
                        .join(&path)
                        .canonicalize()
                        .is_ok_and(|p| p.starts_with(&private))
                {
                    return None;
                }
                Some((path, name, is_directory))
            })
            .collect::<Vec<_>>();
        entries.sort_by(|a, b| {
            b.2.cmp(&a.2)
                .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
        });
        Ok(
            json!({"entries":entries.into_iter().map(|(path,name,is_directory)|json!({"path":path,"name":name,"directory":is_directory})).collect::<Vec<_>>(),"truncated":truncated,"directory":directory}),
        )
    }
    pub fn search(&self, query: &str) -> Result<Value, String> {
        if query.len() > 256 {
            return Err("File query exceeds 256 bytes".into());
        }
        let started = Instant::now();
        let private_storage = self
            .private_storage
            .canonicalize()
            .map_err(|e| e.to_string())?;
        let query = query.to_lowercase();
        let mut scored: Vec<((u8, i32), String)> = Vec::new();
        let mut truncated = false;
        let mut walker = ignore::WalkBuilder::new(self.project.root());
        walker.follow_links(false).max_depth(Some(32)).hidden(false);
        walker.filter_entry(move |e| {
            e.path()
                .canonicalize()
                .is_ok_and(|p| !p.starts_with(&private_storage))
                && e.path()
                    .file_name()
                    .and_then(|s| s.to_str())
                    .is_none_or(|s| !excluded_component(s))
        });
        for (index, entry) in walker.build().enumerate() {
            if index >= 10_000
                || started.elapsed() > Duration::from_millis(200)
                || scored.len() >= 400
            {
                truncated = true;
                break;
            }
            let entry = entry.map_err(|e| e.to_string())?;
            if !entry
                .file_type()
                .is_some_and(|t| t.is_file() && !t.is_symlink())
            {
                continue;
            }
            let path = slash_relative(
                entry
                    .path()
                    .strip_prefix(self.project.root())
                    .map_err(|e| e.to_string())?,
            );
            if valid_path(&path).is_ok()
                && let Some(rank) = match_file_path(&path, &query)
            {
                scored.push((rank, path));
            }
        }
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        if scored.len() > 100 {
            truncated = true;
            scored.truncate(100);
        }
        let paths: Vec<String> = scored.into_iter().map(|(_, path)| path).collect();
        Ok(json!({"paths":paths,"truncated":truncated,"scope":"current_project","limit":100}))
    }

    /// Resolve only explicit, regular project files without reading their contents.
    pub fn resolve(&self, paths: &[String]) -> Result<Value, String> {
        if paths.len() > 64 {
            return Err("Too many project file references".into());
        }
        let storage = self
            .private_storage
            .canonicalize()
            .map_err(|e| e.to_string())?;
        let found: Vec<_> = paths
            .iter()
            .filter(|path| {
                valid_path(path).is_ok()
                    && self.project.file_snapshot(path, 0).is_ok()
                    && self
                        .project
                        .root()
                        .join(path)
                        .canonicalize()
                        .is_ok_and(|target| !target.starts_with(&storage))
            })
            .collect();
        Ok(json!({"paths":found}))
    }

    pub fn preview(&self, path: &str, start: u64, end: u64) -> Result<Value, String> {
        valid_path(path)?;
        let storage = self
            .private_storage
            .canonicalize()
            .map_err(|e| e.to_string())?;
        let target = self
            .project
            .root()
            .join(path)
            .canonicalize()
            .map_err(|e| e.to_string())?;
        if target.starts_with(storage) {
            return Err("Private CLAT storage is not project file context".into());
        }
        if start == 0 || end < start || end - start >= 200 || end > 100_000 {
            return Err("Preview range: 1-based, at most 200 lines, end <= 100000".into());
        }
        let (bytes, metadata) = self
            .project
            .file_snapshot(path, READ_CAP + 1)
            .map_err(|e| e.to_string())?;
        if bytes.contains(&0) {
            return Err(
                "Binary file preview unsupported; use the existing image attachment workflow"
                    .into(),
            );
        }
        let truncated = bytes.len() > READ_CAP;
        let slice = &bytes[..bytes.len().min(READ_CAP)];
        let text = match std::str::from_utf8(slice) {
            Ok(s) => s,
            Err(e) if truncated && e.error_len().is_none() => {
                std::str::from_utf8(&slice[..e.valid_up_to()]).map_err(|e| e.to_string())?
            }
            Err(_) => return Err("Preview supports UTF-8 text only".into()),
        };
        let lines: Vec<_> = text.split('\n').collect();
        let first = start as usize - 1;
        if first >= lines.len() {
            return Err(if truncated {
                "Range not in bounded prefix"
            } else {
                "Range beyond end of file"
            }
            .into());
        }
        let last = (end as usize).min(lines.len());
        let content = lines[first..last].join("\n");
        let modified_time = metadata.modified().map_err(|e| e.to_string())?.into_std();
        let modified = format!("{modified_time:?}");
        let modified_at_ms = modified_time
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|d| d.as_millis());
        let version =
            digest(format!("{}:{}:{}", modified, metadata.len(), digest(&bytes)).as_bytes());
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_millis();
        Ok(
            json!({"path":path,"start_line":start,"end_line":last,"content":content,"version":version,
            "modified":modified,"modified_at_ms":modified_at_ms,"read_at_ms":now,"truncated":truncated,"scope":"current_project",
            "reference_semantics":"fixed_editable_text_snapshot","presentation":crate::i18n::UiMessage::new("web.file_preview_note"),"note":"Bounded UTF-8 preview. Refresh/recheck to detect staleness; no live file binding."}),
        )
    }

    pub fn reference(
        &self,
        path: &str,
        start: u64,
        end: u64,
        expected: &str,
    ) -> Result<Value, String> {
        let mut preview = self.preview(path, start, end)?;
        if preview["version"] != expected {
            return Err("File changed since preview; refresh before quoting".into());
        }
        let content = preview["content"].as_str().unwrap();
        if content.len() > 32 * 1024 {
            return Err("Quoted snapshot exceeds 32 KiB; narrow the line range".into());
        }
        let quoted = content
            .lines()
            .map(|l| format!("> {l}"))
            .collect::<Vec<_>>()
            .join("\n");
        preview["reference"] = json!(format!(
            "File snapshot `{path}` lines {}-{} (version {expected}; fixed text, not a live path):\n{quoted}\n",
            preview["start_line"], preview["end_line"]
        ));
        Ok(preview)
    }
}

fn excluded_component(name: &str) -> bool {
    let n = name.to_lowercase();
    n == ".git"
        || n == ".clat"
        || n == ".release-secrets"
        || n == "node_modules"
        || n == "target"
        || n.starts_with(".env")
        || n.starts_with(".clat-restore-")
        || n.ends_with(".pem")
        || n.ends_with(".key")
        || matches!(
            n.as_str(),
            "credentials.json" | "web-token" | "id_rsa" | "id_ed25519" | ".ssh"
        )
}
/// 项目相对路径一律用 `/`。Windows 上 `Path` 的显示形式是 `\`，
/// 直接送进 [`valid_path`] 会被整份拒绝，文件搜索就变成空列表。
fn slash_relative(path: &Path) -> String {
    path.components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn valid_path(path: &str) -> Result<(), String> {
    if path.is_empty()
        || path.len() > 4096
        || path.contains(['\\', '\0', '\n', '\r'])
        || Path::new(path).components().any(
            |c| !matches!(c, Component::Normal(s) if !excluded_component(&s.to_string_lossy())),
        )
    {
        return Err("File path must be a non-sensitive project-relative path".into());
    }
    Ok(())
}

/// 项目文件路径匹配：先按完整子串（tier=1）与模糊子序列（tier=0）分级，再在同级内评分，
/// 避免长模糊查询累积加分反超完整子串命中。
fn match_file_path(path: &str, query_lower: &str) -> Option<(u8, i32)> {
    if query_lower.is_empty() {
        let depth = path.bytes().filter(|&byte| byte == b'/').count() as i32;
        return Some((1, -depth));
    }
    let lower = path.to_lowercase();
    if let Some(pos) = lower.find(query_lower) {
        let boundary = pos == 0 || matches!(lower.as_bytes()[pos - 1], b'/' | b'-' | b'_' | b'.');
        let bonus = if boundary { 80 } else { 0 };
        return Some((
            1,
            500 + bonus - pos as i32 - (lower.len() as i32).min(120) / 4,
        ));
    }
    let h_chars: Vec<char> = lower.chars().collect();
    let mut hi = 0usize;
    let mut score = 100i32;
    let mut prev: Option<usize> = None;
    for qc in query_lower.chars() {
        let mut found = None;
        while hi < h_chars.len() {
            if h_chars[hi] == qc {
                found = Some(hi);
                hi += 1;
                break;
            }
            hi += 1;
        }
        let pos = found?;
        if prev.is_some_and(|p| p + 1 == pos) {
            score += 24;
        } else if let Some(p) = prev {
            score -= ((pos - p - 1) as i32).min(20);
        }
        if pos == 0 || matches!(h_chars[pos - 1], '/' | '-' | '_' | '.') {
            score += 32;
        }
        prev = Some(pos);
    }
    Some((0, score - (h_chars.len() as i32).min(120) / 4))
}

#[cfg(test)]
mod tests;
