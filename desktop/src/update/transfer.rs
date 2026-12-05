use clat_core::client_ports::upgrade::{
    ResumeAction, accept_chunk, classify_resume, existing_prefix, incoming_path,
    keep_longer_prefix, replace_file, resume_total,
};
use std::path::Path;
use std::time::Duration;
use tauri_plugin_updater::Update;

const MAX_PACKAGE_BYTES: u64 = 512 * 1024 * 1024;

pub(crate) async fn download_resumed(
    update: &Update,
    partial: &Path,
    mut progress: impl FnMut(u64, Option<u64>),
) -> Result<Vec<u8>, String> {
    let mut restarted = false;
    loop {
        let offset = usable_prefix(partial)?;
        let mut response = send(update, offset).await?;
        let status = response.status().as_u16();
        let range = header_text(response.headers(), "content-range");
        let length =
            header_text(response.headers(), "content-length").and_then(|value| value.parse().ok());
        let action = match classify_resume(offset, status, range.as_deref()) {
            Ok(ResumeAction::Restart) if restarted => return Err("range was rejected".into()),
            Ok(ResumeAction::Restart) => {
                restarted = true;
                let _ = std::fs::remove_file(partial);
                continue;
            }
            Err(_) if offset > 0 && !restarted => {
                restarted = true;
                let _ = std::fs::remove_file(partial);
                continue;
            }
            Ok(action) => action,
            Err(error) => return Err(error),
        };
        if resume_total(status, range.as_deref(), length)
            .is_some_and(|total| total > MAX_PACKAGE_BYTES)
        {
            let _ = std::fs::remove_file(partial);
            return Err(format!("download exceeds {MAX_PACKAGE_BYTES} bytes"));
        }
        let total = resume_total(status, range.as_deref(), length);
        let written =
            write_body(partial, action, &mut response, length, total, &mut progress).await?;
        if length.is_some_and(|expected| written != expected) {
            return Err("connection closed early".into());
        }
        return read_package(partial);
    }
}

fn usable_prefix(partial: &Path) -> Result<u64, String> {
    let offset = existing_prefix(partial)?;
    if offset > MAX_PACKAGE_BYTES {
        let _ = std::fs::remove_file(partial);
        return Ok(0);
    }
    Ok(offset)
}

async fn send(update: &Update, offset: u64) -> Result<reqwest::Response, String> {
    let mut headers = update.headers.clone();
    if offset > 0 {
        headers.insert(
            reqwest::header::RANGE,
            reqwest::header::HeaderValue::from_str(&format!("bytes={offset}-"))
                .map_err(|error| error.to_string())?,
        );
    }
    client(update)?
        .get(update.download_url.clone())
        .headers(headers)
        .send()
        .await
        .map_err(|error| error.to_string())
}

fn client(update: &Update) -> Result<reqwest::Client, String> {
    let timeout = update.timeout.unwrap_or(Duration::from_secs(10 * 60));
    let mut builder = reqwest::Client::builder()
        .user_agent(format!("clat-desktop/{}", env!("CARGO_PKG_VERSION")))
        .timeout(timeout);
    if update.no_proxy {
        builder = builder.no_proxy();
    } else if let Some(proxy) = &update.proxy {
        builder = builder.proxy(reqwest::Proxy::all(proxy.as_str()).map_err(|e| e.to_string())?);
    }
    builder.build().map_err(|error| error.to_string())
}

fn header_text(headers: &reqwest::header::HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

async fn write_body(
    dest: &Path,
    action: ResumeAction,
    response: &mut reqwest::Response,
    length: Option<u64>,
    total: Option<u64>,
    progress: &mut impl FnMut(u64, Option<u64>),
) -> Result<u64, String> {
    let (mut file, mut position, incoming) = open_for(dest, &action)?;
    let started = position;
    if let ResumeAction::Append { offset } = action {
        progress(offset, total);
    }
    let result = loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                position = accept_chunk(&mut file, &chunk, position, MAX_PACKAGE_BYTES)?;
                progress(position, total);
            }
            Ok(None) => break Ok(position - started),
            Err(error) => break Err(error.to_string()),
        }
    };
    drop(file);
    settle(dest, incoming, length, result)
}

fn settle(
    dest: &Path,
    incoming: Option<std::path::PathBuf>,
    length: Option<u64>,
    result: Result<u64, String>,
) -> Result<u64, String> {
    match result {
        Ok(written) if length.is_some_and(|expected| written != expected) => {
            if let Some(path) = incoming.as_deref() {
                keep_longer_prefix(dest, path);
            }
            Ok(written)
        }
        Ok(written) => {
            if let Some(path) = incoming.as_deref() {
                replace_file(path, dest)?;
            }
            Ok(written)
        }
        Err(error) => {
            if let Some(path) = incoming.as_deref() {
                keep_longer_prefix(dest, path);
            }
            Err(error)
        }
    }
}

fn open_for(
    dest: &Path,
    action: &ResumeAction,
) -> Result<(std::fs::File, u64, Option<std::path::PathBuf>), String> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    match action {
        ResumeAction::Append { offset } => {
            let file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dest)
                .map_err(|error| error.to_string())?;
            Ok((file, *offset, None))
        }
        ResumeAction::Replace | ResumeAction::Restart => {
            let incoming = incoming_path(dest);
            let file = std::fs::File::create(&incoming).map_err(|error| error.to_string())?;
            Ok((file, 0, Some(incoming)))
        }
    }
}

fn read_package(path: &Path) -> Result<Vec<u8>, String> {
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_PACKAGE_BYTES {
        let _ = std::fs::remove_file(path);
        return Err(format!("download exceeds {MAX_PACKAGE_BYTES} bytes"));
    }
    Ok(bytes)
}
