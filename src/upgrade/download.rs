use super::*;
use std::time::Instant;

type Reporter<'a> = &'a mut dyn FnMut(UpgradeProgress);

const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(50);
const PROGRESS_EMIT_BYTES: u64 = 128 * 1024;

/// Download, continuing a partial file for this asset URL, then verify.
pub(super) fn download_asset(
    asset: &ReleaseAsset,
    checksum: &ReleaseAsset,
    index: &ReleaseAsset,
    work_dir: &Path,
    release_tag: &str,
    report: Reporter<'_>,
) -> Result<PathBuf, String> {
    for candidate in [asset, checksum, index] {
        validate_asset_name(&candidate.name)?;
    }
    if !is_allowed_download_host(&asset.url) {
        return Err(format!(
            "download {}: unexpected release host ({})",
            asset.name, asset.url
        ));
    }
    report(UpgradeProgress::Downloading);
    let (slot, actual) = download_to_slot(asset, work_dir, report)?;
    prepare_downloaded_asset(asset, slot, work_dir, report, || {
        verify_checksum(checksum, index, &actual, &asset.name, release_tag)
    })
}

const MAX_ASSET_BYTES: u64 = 256 * 1024 * 1024;

fn download_to_slot(
    asset: &ReleaseAsset,
    work_dir: &Path,
    report: Reporter<'_>,
) -> Result<(PathBuf, String), String> {
    let directory = super::resume::upgrade_partial_dir();
    fs::create_dir_all(&directory)
        .map_err(|error| format!("stage download {}: {error}", asset.name))?;
    let cache = super::resume::partial_path(&directory, &asset.url);
    super::resume::retain_partial(&directory, &cache);
    resume_into(&asset.url, &asset.name, &cache, MAX_ASSET_BYTES, report)?;
    let actual = hash_file(&cache, &asset.name)?;
    let slot = work_dir.join(if is_bare_binary(&asset.name) {
        "clat-download"
    } else {
        &asset.name
    });
    fs::copy(&cache, &slot).map_err(|error| format!("stage download {}: {error}", asset.name))?;
    let _ = fs::remove_file(&cache);
    Ok((slot, actual))
}

fn resume_into(
    url: &str,
    name: &str,
    dest: &Path,
    max: u64,
    report: Reporter<'_>,
) -> Result<(), String> {
    let mut restarted = false;
    loop {
        let offset = usable_prefix(dest, max)?;
        let response = fetch_asset(url, name, offset)?;
        let (parts, mut body) = response.into_parts();
        let status = parts.status.as_u16();
        let range = header_text(&parts.headers, "content-range");
        let length =
            header_text(&parts.headers, "content-length").and_then(|value| value.parse().ok());
        let action = match super::resume::classify_resume(offset, status, range.as_deref()) {
            Ok(action) => action,
            Err(_) if offset > 0 && !restarted => {
                restarted = true;
                let _ = fs::remove_file(dest);
                continue;
            }
            Err(error) => return Err(format!("download {name}: {error}")),
        };
        if let super::resume::ResumeAction::Restart = action {
            if restarted {
                return Err(format!("download {name}: range was rejected"));
            }
            restarted = true;
            let _ = fs::remove_file(dest);
            continue;
        }
        let total = super::resume::resume_total(status, range.as_deref(), length);
        if total.is_some_and(|total| total > max) {
            let _ = fs::remove_file(dest);
            return Err(format!("download {name}: asset larger than {max} bytes"));
        }
        let spec = WriteSpec {
            name,
            dest,
            action,
            length,
            total,
            max,
        };
        let written = write_response(spec, body.as_reader(), report)?;
        if length.is_some_and(|expected| written != expected) {
            return Err(format!("download {name}: connection closed early"));
        }
        return Ok(());
    }
}

fn usable_prefix(dest: &Path, max: u64) -> Result<u64, String> {
    let offset = super::resume::existing_prefix(dest)?;
    if offset > max {
        let _ = fs::remove_file(dest);
        return Ok(0);
    }
    Ok(offset)
}

fn fetch_asset(
    url: &str,
    name: &str,
    offset: u64,
) -> Result<ureq::http::Response<ureq::Body>, String> {
    let mut request = agent()
        .get(url)
        .header("User-Agent", format!("clat/{}", env!("CARGO_PKG_VERSION")));
    if offset > 0 {
        request = request.header("Range", format!("bytes={offset}-"));
    }
    let mut config = request.config().http_status_as_error(false);
    // Loopback is the test fixture. A configured proxy must not steal it.
    if url.starts_with("http://127.0.0.1") || url.starts_with("http://localhost") {
        config = config.proxy(None);
    }
    config
        .build()
        .call()
        .map_err(|error| format!("download {name}: {error}"))
}

fn header_text(headers: &ureq::http::HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

struct WriteSpec<'a> {
    name: &'a str,
    dest: &'a Path,
    action: super::resume::ResumeAction,
    length: Option<u64>,
    total: Option<u64>,
    max: u64,
}

struct ProgressThrottle {
    total: Option<u64>,
    last_reported: u64,
    last_emit: Instant,
}

impl ProgressThrottle {
    fn start(initial: u64, total: Option<u64>, report: Reporter<'_>) -> Self {
        report(UpgradeProgress::DownloadProgress {
            downloaded: initial,
            total,
        });
        Self {
            total,
            last_reported: initial,
            last_emit: Instant::now(),
        }
    }

    fn on_advance(&mut self, position: u64, report: Reporter<'_>) {
        let delta = position.saturating_sub(self.last_reported);
        if delta >= PROGRESS_EMIT_BYTES || self.last_emit.elapsed() >= PROGRESS_EMIT_INTERVAL {
            self.emit(position, report);
        }
    }

    fn finish(&mut self, position: u64, report: Reporter<'_>) {
        if position != self.last_reported {
            self.emit(position, report);
        }
    }

    fn emit(&mut self, position: u64, report: Reporter<'_>) {
        self.last_reported = position;
        self.last_emit = Instant::now();
        report(UpgradeProgress::DownloadProgress {
            downloaded: position,
            total: self.total,
        });
    }
}

fn write_response(
    spec: WriteSpec<'_>,
    mut body: impl Read,
    report: Reporter<'_>,
) -> Result<u64, String> {
    let WriteSpec {
        name,
        dest,
        action,
        length,
        total,
        max,
    } = spec;
    let (mut file, mut position, incoming) = open_for_action(dest, &action)?;
    let mut chunk = vec![0u8; 64 * 1024];
    let written_from = position;
    let mut progress = ProgressThrottle::start(position, total, report);
    let result = loop {
        let read = match body.read(&mut chunk) {
            Ok(0) => break Ok(position - written_from),
            Ok(read) => read,
            Err(error) => break Err(format!("read {name}: {error}")),
        };
        match super::resume::accept_chunk(&mut file, &chunk[..read], position, max) {
            Ok(next) => {
                position = next;
                progress.on_advance(position, report);
            }
            Err(error) => {
                drop(file);
                let _ = fs::remove_file(dest);
                if let Some(path) = &incoming {
                    let _ = fs::remove_file(path);
                }
                return Err(format!("download {name}: {error}"));
            }
        }
    };
    progress.finish(position, report);
    drop(file);
    match result {
        Ok(written) if length.is_some_and(|expected| written != expected) => {
            if let Some(path) = incoming {
                super::resume::keep_longer_prefix(dest, &path);
            }
            Ok(written)
        }
        Ok(written) => finish_incoming(dest, incoming.as_deref(), written),
        Err(error) => {
            if let Some(path) = incoming {
                super::resume::keep_longer_prefix(dest, &path);
            }
            Err(error)
        }
    }
}

fn open_for_action(
    dest: &Path,
    action: &super::resume::ResumeAction,
) -> Result<(fs::File, u64, Option<PathBuf>), String> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("stage download: {error}"))?;
    }
    match action {
        super::resume::ResumeAction::Append { offset } => {
            let file = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dest)
                .map_err(|error| format!("stage download: {error}"))?;
            Ok((file, *offset, None))
        }
        super::resume::ResumeAction::Replace | super::resume::ResumeAction::Restart => {
            let incoming = super::resume::incoming_path(dest);
            let file =
                fs::File::create(&incoming).map_err(|error| format!("stage download: {error}"))?;
            Ok((file, 0, Some(incoming)))
        }
    }
}

fn finish_incoming(dest: &Path, incoming: Option<&Path>, written: u64) -> Result<u64, String> {
    if let Some(path) = incoming {
        super::resume::replace_file(path, dest)?;
    }
    Ok(written)
}

fn hash_file(path: &Path, name: &str) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let mut file = fs::File::open(path).map_err(|error| format!("read {name}: {error}"))?;
    let mut hasher = Sha256::new();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut chunk)
            .map_err(|error| format!("read {name}: {error}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&chunk[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn prepare_downloaded_asset(
    asset: &ReleaseAsset,
    slot: PathBuf,
    work_dir: &Path,
    report: Reporter<'_>,
    verify: impl FnOnce() -> Result<(), String>,
) -> Result<PathBuf, String> {
    report(UpgradeProgress::Verifying);
    verify()?;
    let binary = if is_bare_binary(&asset.name) {
        verify_executable_file(&slot)?;
        slot
    } else {
        report(UpgradeProgress::Extracting);
        extract_asset(asset, &slot, work_dir)?
    };
    report(UpgradeProgress::Verified);
    Ok(binary)
}

fn extract_asset(asset: &ReleaseAsset, archive: &Path, work_dir: &Path) -> Result<PathBuf, String> {
    validate_archive(archive, &asset.name)?;
    // Windows ships bsdtar; Unix retains the existing unzip path for ZIPs.
    let output = if asset.name.ends_with(".zip") && !cfg!(windows) {
        Command::new("unzip")
            .arg("-o")
            .arg(archive)
            .arg("-d")
            .arg(work_dir)
            .output()
    } else {
        Command::new("tar")
            .arg(if asset.name.ends_with(".zip") {
                "-xf"
            } else {
                "-xzf"
            })
            .arg(archive)
            .arg("-C")
            .arg(work_dir)
            .output()
    }
    .map_err(|error| format!("launch extractor for {}: {error}", asset.name))?;
    if !output.status.success() {
        return Err(format!(
            "extract {}: {}",
            asset.name,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    reject_extracted_links(work_dir)?;
    let stem = asset.name.split('.').next().unwrap_or("clat");
    for candidate in ["clat.exe", "clat", stem] {
        let path = work_dir.join(candidate);
        if fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_file()) {
            verify_executable_file(&path)?;
            return Ok(path);
        }
    }
    Err(format!(
        "extract {}: binary not found in archive",
        asset.name
    ))
}

#[cfg(test)]
mod tests;
