//! Secret-free web selection. Credential bytes stay in credentials.json.
use super::*;
use std::io::Read;
impl ControlStorage {
    pub(crate) fn web_update_lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.web_updates
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    pub(crate) fn web_settings(&self) -> Result<serde_json::Value, String> {
        let _lock = self.lock();
        let name = "web.json";
        match self.dir.symlink_metadata(name) {
            Ok(meta) if !meta.is_file() || meta.file_type().is_symlink() => {
                return Err("invalid web settings file".into());
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(serde_json::json!({})),
            Err(e) => return Err(e.to_string()),
            _ => {}
        }
        let mut options = cap_std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt as _;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        #[cfg(windows)]
        {
            use cap_std::fs::OpenOptionsExt as _;
            options.custom_flags(
                windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT,
            );
        }
        let mut text = String::new();
        self.dir
            .open_with(name, &options)
            .map_err(|e| e.to_string())?
            .take(16385)
            .read_to_string(&mut text)
            .map_err(|e| e.to_string())?;
        if text.len() > 16384 {
            return Err("web settings exceed limit".into());
        }
        serde_json::from_str(&text).map_err(|e| e.to_string())
    }
    pub(crate) fn save_web_settings(&self, value: &serde_json::Value) -> Result<(), String> {
        let _lock = self.lock();
        let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
        crate::private_fs::write_text_atomic(&self.dir, &self.root, "web.json", &text)
    }
    /// 私有地址同意记忆(web-consents.json)。v1 只按主机；v2 起
    /// “始终允许”记 IANA 特殊段（如 `198.18.0.0/15`），主机列表只留给
    /// 旧文件。无密钥，独立于 web.json。
    pub(crate) fn web_consent_memory(&self) -> Result<WebConsentMemory, String> {
        let _lock = self.lock();
        self.web_consent_memory_locked()
    }

    /// 无锁内层读(调用方必须已持有 self.lock();std Mutex 非重入)。
    fn web_consent_memory_locked(&self) -> Result<WebConsentMemory, String> {
        let name = "web-consents.json";
        let bytes = match self.dir.open(name) {
            Ok(mut file) => {
                let mut buffer = Vec::new();
                file.read_to_end(&mut buffer).map_err(|e| e.to_string())?;
                if buffer.len() > 65_536 {
                    return Err("web consents file too large".into());
                }
                buffer
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(WebConsentMemory::default());
            }
            Err(e) => return Err(e.to_string()),
        };
        let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if value["unit"]["name"] != "web-consents" {
            return Err("invalid web consents unit".into());
        }
        let version = value["unit"]["version"].as_u64();
        if !matches!(version, Some(1) | Some(2)) {
            return Err("invalid web consents unit".into());
        }
        Ok(WebConsentMemory {
            hosts: string_list(&value["hosts"]),
            ranges: if version == Some(2) {
                string_list(&value["ranges"])
            } else {
                Vec::new()
            },
        })
    }

    /// 追加网段，必要时再记一个无法归段的主机。先入先出，各上限 256。
    pub(crate) fn save_web_consent_grant(
        &self,
        ranges: &[String],
        host: Option<&str>,
    ) -> Result<(), String> {
        let _lock = self.lock();
        let mut memory = self.web_consent_memory_locked()?;
        if let Some(host) = host {
            push_capped(&mut memory.hosts, host);
        }
        for range in ranges {
            push_capped(&mut memory.ranges, range);
        }
        let value = serde_json::json!({
            "unit": {"name": "web-consents", "version": 2},
            "hosts": memory.hosts,
            "ranges": memory.ranges,
        });
        let text = serde_json::to_string(&value).map_err(|e| e.to_string())?;
        crate::private_fs::write_text_atomic(&self.dir, &self.root, "web-consents.json", &text)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct WebConsentMemory {
    pub(crate) hosts: Vec<String>,
    pub(crate) ranges: Vec<String>,
}

fn string_list(value: &serde_json::Value) -> Vec<String> {
    value
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn push_capped(items: &mut Vec<String>, item: &str) {
    if items.iter().any(|existing| existing == item) {
        return;
    }
    items.push(item.to_owned());
    while items.len() > 256 {
        items.remove(0);
    }
}
