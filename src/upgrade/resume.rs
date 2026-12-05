//! 同一个发布地址的半成品可以接着下。206 才拼到已有字节后面；
//! 200 表示服务器忽略了 Range，整段换掉前缀；416 丢掉前缀并只重下一次。
//! 签名和校验和仍要等这一份收齐。
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, Eq)]
pub enum ResumeAction {
    Replace,
    Append { offset: u64 },
    Restart,
}

pub fn classify_resume(
    offset: u64,
    status: u16,
    content_range: Option<&str>,
) -> Result<ResumeAction, String> {
    if offset == 0 {
        return if status == 200 {
            Ok(ResumeAction::Replace)
        } else {
            Err(format!("download failed: HTTP {status}"))
        };
    }
    match status {
        206 => {
            let start = content_range_start(content_range)?;
            if start != offset {
                return Err(format!("download resumed at {start}, expected {offset}"));
            }
            Ok(ResumeAction::Append { offset })
        }
        200 => Ok(ResumeAction::Replace),
        416 => Ok(ResumeAction::Restart),
        other => Err(format!("download failed: HTTP {other}")),
    }
}

pub fn resume_total(
    status: u16,
    content_range: Option<&str>,
    content_length: Option<u64>,
) -> Option<u64> {
    if status == 206 {
        return content_range.and_then(content_range_total);
    }
    content_length
}

pub fn partial_path(directory: &Path, url: &str) -> PathBuf {
    let digest = super::sha256_hex(url.as_bytes());
    directory.join(format!("{}.partial", &digest[..32]))
}

pub fn upgrade_partial_dir() -> PathBuf {
    cache_root().join("upgrade-partial")
}

pub fn desktop_partial_dir() -> PathBuf {
    cache_root().join("desktop-update")
}

pub fn existing_prefix(path: &Path) -> Result<u64, String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => Ok(meta.len()),
        Ok(_) => {
            fs::remove_file(path).map_err(|error| format!("remove non-file partial: {error}"))?;
            Ok(0)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(0),
        Err(error) => Err(format!("inspect partial download: {error}")),
    }
}

pub fn retain_partial(directory: &Path, keep: &Path) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.path() != keep {
            let _ = fs::remove_file(entry.path());
        }
    }
}

pub fn incoming_path(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(".incoming");
    dest.with_file_name(name)
}

pub fn replace_file(from: &Path, to: &Path) -> Result<(), String> {
    if to.exists() {
        fs::remove_file(to).map_err(|error| format!("stage download: {error}"))?;
    }
    fs::rename(from, to).or_else(|_| {
        fs::copy(from, to).map_err(|error| format!("stage download: {error}"))?;
        let _ = fs::remove_file(from);
        Ok(())
    })
}

pub fn keep_longer_prefix(dest: &Path, incoming: &Path) {
    let incoming_len = fs::symlink_metadata(incoming)
        .ok()
        .filter(|meta| meta.is_file())
        .map(|meta| meta.len())
        .unwrap_or(0);
    let dest_len = existing_prefix(dest).unwrap_or(0);
    if incoming_len > dest_len {
        let _ = replace_file(incoming, dest);
    } else {
        let _ = fs::remove_file(incoming);
    }
}

pub fn accept_chunk(
    file: &mut fs::File,
    chunk: &[u8],
    position: u64,
    max: u64,
) -> Result<u64, String> {
    let next = position.saturating_add(chunk.len() as u64);
    if next > max {
        return Err(format!("download exceeds {max} bytes"));
    }
    file.write_all(chunk)
        .map_err(|error| format!("write download: {error}"))?;
    Ok(next)
}

fn cache_root() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("clat")
}

fn content_range_start(header: Option<&str>) -> Result<u64, String> {
    split_content_range(header)
        .map(|(start, _)| start)
        .ok_or_else(|| "download resume missing Content-Range".to_owned())
}

fn content_range_total(header: &str) -> Option<u64> {
    split_content_range(Some(header)).and_then(|(_, total)| total)
}

fn split_content_range(header: Option<&str>) -> Option<(u64, Option<u64>)> {
    let rest = header?.trim().strip_prefix("bytes ")?;
    let (span, total) = rest.split_once('/')?;
    let (start, _) = span.split_once('-')?;
    let start = start.parse().ok()?;
    let total = if total == "*" {
        None
    } else {
        Some(total.parse().ok()?)
    };
    Some((start, total))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_appends_only_a_matching_partial_response() {
        assert_eq!(
            classify_resume(0, 200, None).unwrap(),
            ResumeAction::Replace
        );
        assert_eq!(
            classify_resume(40, 206, Some("bytes 40-99/100")).unwrap(),
            ResumeAction::Append { offset: 40 }
        );
        assert_eq!(
            classify_resume(40, 200, None).unwrap(),
            ResumeAction::Replace
        );
        assert_eq!(
            classify_resume(40, 416, None).unwrap(),
            ResumeAction::Restart
        );
        assert!(classify_resume(40, 206, Some("bytes 0-99/100")).is_err());
        assert!(classify_resume(40, 206, None).is_err());
        assert_eq!(
            resume_total(206, Some("bytes 40-99/100"), Some(60)),
            Some(100)
        );
        assert_eq!(resume_total(200, None, Some(100)), Some(100));
    }

    #[test]
    fn chunks_stop_at_the_size_cap_without_writing_past_it() {
        let dir = std::env::temp_dir().join(format!(
            "clat-resume-cap-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("partial");
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .unwrap();
        accept_chunk(&mut file, b"abc", 0, 4).unwrap();
        let error = accept_chunk(&mut file, b"de", 3, 4).unwrap_err();
        drop(file);
        assert!(error.contains("exceeds"), "{error}");
        assert_eq!(fs::read(&path).unwrap(), b"abc");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn partial_files_are_keyed_by_url_and_a_new_url_drops_the_old_one() {
        let left = partial_path(Path::new("cache"), "https://cdn.artec.net/clat/v1/a");
        let right = partial_path(Path::new("cache"), "https://cdn.artec.net/clat/v2/a");
        assert_ne!(left, right);
        let dir = std::env::temp_dir().join(format!(
            "clat-resume-key-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let keep = dir.join("keep.partial");
        fs::write(&keep, b"keep").unwrap();
        fs::write(dir.join("old.partial"), b"old").unwrap();
        retain_partial(&dir, &keep);
        assert_eq!(fs::read(&keep).unwrap(), b"keep");
        assert!(!dir.join("old.partial").exists());
        let _ = fs::remove_dir_all(dir);
    }
}
