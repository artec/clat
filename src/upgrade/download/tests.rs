use super::*;
use crate::upgrade::tests::upgrade_temp;

fn asset(name: &str) -> ReleaseAsset {
    ReleaseAsset {
        name: name.into(),
        url: "https://github.com/unused".into(),
    }
}

#[test]
fn upgrade_bad_signature_never_extracts_or_reports_verified() {
    let folder = upgrade_temp("progress-signature");
    let archive = folder.join("clat-test.tar.gz");
    fs::write(
        &archive,
        include_bytes!("../../../tests/fixtures/upgrade-progress.tar.gz"),
    )
    .unwrap();
    let mut phases = vec![];
    let result = prepare_downloaded_asset(
        &asset("clat-test.tar.gz"),
        archive,
        &folder,
        &mut |p| phases.push(p),
        || {
            verify_release_assets(
                "v9999.0.0",
                "clat-test.tar.gz.sha256",
                include_bytes!("../../../tests/fixtures/release-manifest.sha256"),
                b"invalid minisign signature",
                "unused",
                "clat-test.tar.gz",
            )
        },
    );
    assert!(result.is_err());
    assert_eq!(phases, [UpgradeProgress::Verifying]);
    assert!(!folder.join("clat").exists());
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn upgrade_archive_reports_extraction_before_verified_executable() {
    let fixture = include_bytes!("../../../tests/fixtures/upgrade-progress.tar.gz");
    assert!(
        fixture.starts_with(&[0x1f, 0x8b, 0x08]),
        "the .tar.gz fixture must contain gzip bytes; permissive tar implementations can hide a mislabeled plain tar"
    );
    let folder = upgrade_temp("progress-extract");
    let archive = folder.join("clat-test.tar.gz");
    fs::write(&archive, fixture).unwrap();
    let mut phases = vec![];
    let binary = prepare_downloaded_asset(
        &asset("clat-test.tar.gz"),
        archive,
        &folder,
        &mut |p| phases.push(p),
        || Ok(()),
    )
    .unwrap();
    assert_eq!(
        fs::read(binary).unwrap(),
        [0x7f, b'E', b'L', b'F', 1, 2, 3, 4]
    );
    assert_eq!(
        phases,
        [
            UpgradeProgress::Verifying,
            UpgradeProgress::Extracting,
            UpgradeProgress::Verified
        ]
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn upgrade_bare_binary_skips_extraction_but_checks_executable_magic() {
    let folder = upgrade_temp("progress-bare");
    let slot = folder.join("download");
    let mut phases = vec![];
    for bytes in [b"<html>oops".as_slice(), b"\x7fELFtest".as_slice()] {
        fs::write(&slot, bytes).unwrap();
        phases.clear();
        let result = prepare_downloaded_asset(
            &asset("clat-v9999.0.0-test"),
            slot.clone(),
            &folder,
            &mut |p| phases.push(p),
            || Ok(()),
        );
        if bytes.starts_with(b"<") {
            assert!(result.is_err());
            assert_eq!(phases, [UpgradeProgress::Verifying]);
        } else {
            result.unwrap();
            assert_eq!(
                phases,
                [UpgradeProgress::Verifying, UpgradeProgress::Verified]
            );
        }
    }
    fs::remove_dir_all(folder).unwrap();
}

/// 2026-11-23 审计 B-3 判别：兼容分支（Unix 的 ZIP）必须在**解压之前**
/// 拒绝符号链接条目，与 tar 分支一致——不能先解压、落地之后再扫描。
#[cfg(unix)]
#[test]
fn upgrade_zip_with_a_symlink_entry_is_rejected_before_extraction() {
    let dir = upgrade_temp("zip-links");
    let asset_name = "clat-x86_64-unknown-linux-gnu.zip";
    let links = dir.join("links.zip");
    fs::write(
        &links,
        zip_with_entries([
            ("clat", "/bin/true", 0o120_777),
            ("README", "ok", 0o100_644),
        ]),
    )
    .unwrap();
    let error = validate_archive(&links, asset_name)
        .expect_err("a ZIP with a symlink entry must be rejected before extraction");
    assert!(error.contains("link entry"), "{error}");

    // A ZIP of ordinary files keeps passing the pre-check.
    let plain = dir.join("plain.zip");
    fs::write(
        &plain,
        zip_with_entries([("clat", "#!/bin/sh\n", 0o100_755)]),
    )
    .unwrap();
    validate_archive(&plain, asset_name).expect("regular ZIP entries are accepted");
    let _ = fs::remove_dir_all(&dir);
}

/// A stored (uncompressed) ZIP. Entry types live in the central directory's
/// external attributes, which is where zipinfo reads them.
#[cfg(unix)]
fn zip_with_entries<const N: usize>(entries: [(&str, &str, u32); N]) -> Vec<u8> {
    // version 2.0, no flags, stored, 1980-01-01 00:00.
    const FIXED: [u8; 10] = [20, 0, 0, 0, 0, 0, 0, 0, 0x21, 0];
    let mut local = Vec::new();
    let mut central = Vec::new();
    for (name, data, mode) in entries {
        let (offset, size, crc) = (
            local.len() as u32,
            data.len() as u32,
            crc32(data.as_bytes()),
        );
        local.extend_from_slice(b"PK\x03\x04");
        local.extend_from_slice(&FIXED);
        local.extend_from_slice(&crc.to_le_bytes());
        local.extend_from_slice(&size.to_le_bytes());
        local.extend_from_slice(&size.to_le_bytes());
        local.extend_from_slice(&(name.len() as u16).to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(name.as_bytes());
        local.extend_from_slice(data.as_bytes());
        central.extend_from_slice(b"PK\x01\x02");
        central.extend_from_slice(&((3u16 << 8) | 20).to_le_bytes());
        central.extend_from_slice(&FIXED);
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name.len() as u16).to_le_bytes());
        central.extend_from_slice(&[0; 8]);
        central.extend_from_slice(&(mode << 16).to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let mut zip = local;
    let central_offset = zip.len() as u32;
    zip.extend_from_slice(&central);
    zip.extend_from_slice(b"PK\x05\x06");
    zip.extend_from_slice(&[0; 4]);
    zip.extend_from_slice(&(N as u16).to_le_bytes());
    zip.extend_from_slice(&(N as u16).to_le_bytes());
    zip.extend_from_slice(&(central.len() as u32).to_le_bytes());
    zip.extend_from_slice(&central_offset.to_le_bytes());
    zip.extend_from_slice(&0u16.to_le_bytes());
    zip
}

struct Reply {
    status: u16,
    content_range: Option<&'static str>,
    content_length: usize,
    body: &'static [u8],
}

fn resume_fixture(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "clat-resume-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn range_header(request: &str) -> Option<String> {
    request.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("range")
            .then(|| value.trim().to_owned())
    })
}

fn serve(mut handler: impl FnMut(&str) -> Reply + Send + 'static) -> String {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        while std::time::Instant::now() < deadline {
            listener.set_nonblocking(true).unwrap();
            let mut stream = match listener.accept() {
                Ok((stream, _)) => stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    continue;
                }
                Err(_) => return,
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                .unwrap();
            let mut request = Vec::new();
            let mut byte = [0];
            while !request.ends_with(b"\r\n\r\n") && request.len() < 8192 {
                if stream.read_exact(&mut byte).is_err() {
                    return;
                }
                request.push(byte[0]);
            }
            let reply = handler(&String::from_utf8_lossy(&request));
            let mut head = format!(
                "HTTP/1.1 {} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n",
                reply.status, reply.content_length
            );
            if let Some(range) = reply.content_range {
                head.push_str(&format!("Content-Range: {range}\r\n"));
            }
            head.push_str("\r\n");
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(reply.body);
        }
    });
    format!("http://{address}/clat")
}

#[test]
fn interrupted_upgrade_download_continues_from_bytes_already_received() {
    let body: &'static [u8] = b"0123456789abcdefghij";
    let ranges = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let recorded = ranges.clone();
    let url = serve(move |request| {
        let range = range_header(request);
        recorded.lock().unwrap().push(range.clone());
        if range.is_some() {
            Reply {
                status: 206,
                content_range: Some("bytes 8-19/20"),
                content_length: 12,
                body: &body[8..],
            }
        } else {
            Reply {
                status: 200,
                content_range: None,
                content_length: body.len(),
                body: &body[..8],
            }
        }
    });
    let dir = resume_fixture("continue");
    let dest = dir.join("asset.partial");
    let mut first_progress = Vec::new();
    let error = super::resume_into(&url, "clat-test", &dest, 1024, &mut |event| {
        if let UpgradeProgress::DownloadProgress { downloaded, total } = event {
            first_progress.push((downloaded, total));
        }
    })
    .unwrap_err();
    assert!(
        error.contains("closed") || error.contains("read"),
        "{error}"
    );
    assert_eq!(fs::read(&dest).unwrap(), &body[..8]);
    assert_eq!(first_progress.first(), Some(&(0, Some(20))));
    assert_eq!(first_progress.last(), Some(&(8, Some(20))));

    let mut resumed_progress = Vec::new();
    super::resume_into(&url, "clat-test", &dest, 1024, &mut |event| {
        if let UpgradeProgress::DownloadProgress { downloaded, total } = event {
            resumed_progress.push((downloaded, total));
        }
    })
    .unwrap();
    assert_eq!(fs::read(&dest).unwrap(), body);
    assert_eq!(resumed_progress.first(), Some(&(8, Some(20))));
    assert_eq!(resumed_progress.last(), Some(&(20, Some(20))));
    let seen = ranges.lock().unwrap().clone();
    assert_eq!(seen[1].as_deref(), Some("bytes=8-"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn ignored_range_replaces_the_saved_prefix() {
    let body: &'static [u8] = b"HELLO";
    let url = serve(move |_| Reply {
        status: 200,
        content_range: None,
        content_length: body.len(),
        body,
    });
    let dir = resume_fixture("replace");
    let dest = dir.join("asset.partial");
    fs::write(&dest, b"PREFIX-THAT-MUST-NOT-REMAIN").unwrap();
    let mut progress = Vec::new();
    super::resume_into(&url, "clat-test", &dest, 1024, &mut |event| {
        if let UpgradeProgress::DownloadProgress { downloaded, total } = event {
            progress.push((downloaded, total));
        }
    })
    .unwrap();
    assert_eq!(fs::read(&dest).unwrap(), body);
    assert_eq!(progress.first(), Some(&(0, Some(body.len() as u64))));
    assert_eq!(
        progress.last(),
        Some(&(body.len() as u64, Some(body.len() as u64)))
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn rejected_range_downloads_the_asset_once_from_the_start() {
    let body: &'static [u8] = b"fresh-bytes";
    let ranges = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let recorded = ranges.clone();
    let url = serve(move |request| {
        let range = range_header(request);
        recorded.lock().unwrap().push(range.clone());
        if range.is_some() {
            Reply {
                status: 416,
                content_range: None,
                content_length: 0,
                body: b"",
            }
        } else {
            Reply {
                status: 200,
                content_range: None,
                content_length: body.len(),
                body,
            }
        }
    });
    let dir = resume_fixture("restart");
    let dest = dir.join("asset.partial");
    fs::write(&dest, b"stale").unwrap();
    let mut progress = Vec::new();
    super::resume_into(&url, "clat-test", &dest, 1024, &mut |event| {
        if let UpgradeProgress::DownloadProgress { downloaded, total } = event {
            progress.push((downloaded, total));
        }
    })
    .unwrap();
    assert_eq!(fs::read(&dest).unwrap(), body);
    assert_eq!(progress.first(), Some(&(0, Some(body.len() as u64))));
    assert_eq!(
        progress.last(),
        Some(&(body.len() as u64, Some(body.len() as u64)))
    );
    let seen = ranges.lock().unwrap().clone();
    assert_eq!(seen[0].as_deref(), Some("bytes=5-"));
    assert_eq!(seen[1], None);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn streaming_write_emits_monotonic_progress_across_large_and_unknown_total_bodies() {
    let dir = resume_fixture("streaming-progress");
    let dest = dir.join("large.partial");
    // 超过 2 * PROGRESS_EMIT_BYTES（256 KiB）的大流，确保中间节流上报与 100% 收尾都触发。
    let payload = vec![b'x'; 320 * 1024];
    let mut known = Vec::new();
    let written = super::write_response(
        super::WriteSpec {
            name: "clat-test",
            dest: &dest,
            action: super::super::resume::ResumeAction::Replace,
            length: Some(payload.len() as u64),
            total: Some(payload.len() as u64),
            max: 1024 * 1024,
        },
        payload.as_slice(),
        &mut |event| {
            if let UpgradeProgress::DownloadProgress { downloaded, total } = event {
                known.push((downloaded, total));
            }
        },
    )
    .unwrap();
    assert_eq!(written, payload.len() as u64);
    assert!(
        known.len() >= 3,
        "large stream should emit initial, intermediate and final progress: {known:?}"
    );
    assert_eq!(known.first(), Some(&(0, Some(payload.len() as u64))));
    assert_eq!(
        known.last(),
        Some(&(payload.len() as u64, Some(payload.len() as u64)))
    );
    assert!(known.windows(2).all(|pair| pair[0].0 <= pair[1].0));

    // 无 Content-Length 时 total 为 None，但字节数依然精确上报到完成。
    let dest_unknown = dir.join("unknown.partial");
    let small = vec![b'y'; 4096];
    let mut unknown = Vec::new();
    super::write_response(
        super::WriteSpec {
            name: "clat-test",
            dest: &dest_unknown,
            action: super::super::resume::ResumeAction::Replace,
            length: None,
            total: None,
            max: 1024 * 1024,
        },
        small.as_slice(),
        &mut |event| {
            if let UpgradeProgress::DownloadProgress { downloaded, total } = event {
                unknown.push((downloaded, total));
            }
        },
    )
    .unwrap();
    assert_eq!(unknown.first(), Some(&(0, None)));
    assert_eq!(unknown.last(), Some(&(small.len() as u64, None)));
    let _ = fs::remove_dir_all(dir);
}

#[cfg(unix)]
fn crc32(data: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & u32::wrapping_sub(0, crc & 1));
        }
    }
    !crc
}
