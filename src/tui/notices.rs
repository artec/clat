//! Paged view of the embedded open-source notices.
use super::popup::wrap_text;
use std::sync::Mutex;

struct Cache {
    width: usize,
    lines: Vec<String>,
}

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

pub(super) struct NoticePage {
    pub(super) lines: Vec<String>,
    pub(super) total: usize,
    pub(super) offset: usize,
}

pub(super) fn page(width: usize, offset: usize, visible: usize) -> NoticePage {
    let visible = visible.max(1);
    let width = width.max(1);
    let mut cache = CACHE.lock().expect("open-source notices");
    if cache.as_ref().is_none_or(|item| item.width != width) {
        *cache = Some(Cache {
            width,
            lines: wrap_text(&crate::client_ports::legal::text(), width),
        });
    }
    let lines = &cache.as_ref().expect("open-source notices").lines;
    let total = lines.len().max(1);
    let max_scroll = total.saturating_sub(visible);
    let offset = offset.min(max_scroll);
    let end = offset.saturating_add(visible).min(lines.len());
    NoticePage {
        lines: lines.get(offset..end).unwrap_or(&[]).to_vec(),
        total,
        offset,
    }
}
