//! Ten-second reuse of successful vendor reads for the tray's display query.
//!
//! Only a vendor row that carries a value is kept, and only for the account it
//! was read from. A vendor that could not be read, a replaced key, another
//! console account or an expired window all read again. CLAT's own checks never
//! come through here; they read providers immediately.
use super::AccountAllowance;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How long an answered vendor is reused by a following tray opening.
const WINDOW: Duration = Duration::from_secs(10);
/// 防止多存储根或测试进程长期累积过多缓存条目的保守上限。
const MAX_ENTRIES: usize = 256;

type Key = (PathBuf, String);

struct Reused {
    identity: [u8; 32],
    read_at: Instant,
    row: AccountAllowance,
}

static REUSED: Mutex<Option<BTreeMap<Key, Reused>>> = Mutex::new(None);

fn is_fresh(read_at: Instant, now: Instant) -> bool {
    now.checked_duration_since(read_at)
        .is_some_and(|age| age < WINDOW)
}

/// The rows that were read successfully within the window at `now` for exactly
/// these accounts, keyed by vendor.
pub(super) fn reusable_at(
    root: &Path,
    identities: &BTreeMap<&'static str, [u8; 32]>,
    now: Instant,
) -> BTreeMap<&'static str, AccountAllowance> {
    // Reuse is only an optimization: a poisoned lock must not fail the query.
    let mut cache = REUSED.lock().unwrap_or_else(PoisonError::into_inner);
    let entries = cache.get_or_insert_with(BTreeMap::new);
    // 仅清理当前存储根下的过期条目，避免测试并行使用独立时钟时误删其它根的条目。
    entries.retain(|(entry_root, _), reused| entry_root != root || is_fresh(reused.read_at, now));
    identities
        .iter()
        .filter_map(|entry| {
            let key = (root.to_path_buf(), (*entry.0).to_owned());
            let reused = entries.get(&key)?;
            (reused.identity == *entry.1 && is_fresh(reused.read_at, now))
                .then(|| (*entry.0, reused.row.clone()))
        })
        .collect()
}

/// Keep a successful read for the window. A row without a value is not kept,
/// so a vendor that could not be read is retried by the next opening.
pub(super) fn store_at(
    root: &Path,
    vendor: &str,
    identity: [u8; 32],
    row: &AccountAllowance,
    read_at: Instant,
) {
    if row.item.is_none() {
        return;
    }
    let mut cache = REUSED.lock().unwrap_or_else(PoisonError::into_inner);
    let entries = cache.get_or_insert_with(BTreeMap::new);
    // 乱序 join 场景下慢请求可能先于更早完成的快请求落库：只清理比 read_at 更早且已超窗的条目，不误删更新的条目。
    entries.retain(|(entry_root, _), reused| {
        entry_root != root
            || read_at
                .checked_duration_since(reused.read_at)
                .is_none_or(|age| age < WINDOW)
    });
    let key = (root.to_path_buf(), vendor.to_owned());
    if !entries.contains_key(&key)
        && entries.len() >= MAX_ENTRIES
        && let Some(oldest) = entries
            .iter()
            .min_by_key(|(_, reused)| reused.read_at)
            .map(|(old_key, _)| old_key.clone())
    {
        entries.remove(&oldest);
    }
    let entry = Reused {
        identity,
        read_at,
        row: row.clone(),
    };
    entries.insert(key, entry);
}
