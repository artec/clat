//! OSC 8 超链接。目标跟在 span 上，只从最终可见单元格发出。
use crossterm::Command;
use ratatui::text::Line;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const MARK: char = '\u{200B}';
const ONE: char = '\u{200D}';
const ZERO: char = '\u{200C}';

thread_local! {
    static LINKS: RefCell<HashMap<u32, String>> = RefCell::new(HashMap::new());
    static NEXT_ID: Cell<u32> = const { Cell::new(1) };
    static QUEUE: RefCell<Vec<(u16, u16, String)>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn stamp_link(label: &str, url: &str) -> String {
    let Some(url) = sanitize_url(url) else {
        return label.to_owned();
    };
    let id = NEXT_ID.with(|cell| {
        let id = cell.get().max(1);
        cell.set(id.wrapping_add(1).max(1));
        id
    });
    LINKS.with(|map| {
        map.borrow_mut().insert(id, url);
    });
    format!("{}{label}", encode_id(id))
}

fn encode_id(id: u32) -> String {
    let mut out = String::from(MARK);
    for shift in (0..32).rev() {
        out.push(if (id >> shift) & 1 == 1 { ONE } else { ZERO });
    }
    out
}

fn decode_id(text: &str) -> Option<u32> {
    let start = text.find(MARK)?;
    let mut id = 0u32;
    let mut count = 0u32;
    for bit in text[start + MARK.len_utf8()..].chars() {
        if bit != ONE && bit != ZERO {
            break;
        }
        id = (id << 1) | u32::from(bit == ONE);
        count += 1;
        if count == 32 {
            break;
        }
    }
    (count == 32).then_some(id)
}

fn strip_marks(text: &str) -> String {
    text.chars()
        .filter(|ch| !matches!(*ch, MARK | ONE | ZERO))
        .collect()
}

pub(super) fn sanitize_url(raw: &str) -> Option<String> {
    if raw.chars().any(forbidden) {
        return None;
    }
    let cleaned: String = raw.chars().filter(|ch| !ch.is_control()).collect();
    (!cleaned.is_empty()).then_some(cleaned)
}

fn forbidden(ch: char) -> bool {
    matches!(ch, '\u{1b}' | '\u{7}' | '\n' | '\r')
}

pub(super) fn hyperlink_sequence(url: &str, text: &str) -> Option<String> {
    let url = sanitize_url(url)?;
    let text = sanitize_url(text)?;
    Some(format!("\u{1b}]8;;{url}\u{1b}\\{text}\u{1b}]8;;\u{1b}\\"))
}

pub(super) fn path_url(text: &str) -> Option<String> {
    let path = strip_marks(text).trim().to_owned();
    if path.starts_with('/') && !path.contains(char::is_whitespace) {
        sanitize_url(&format!("file://{path}"))
    } else {
        None
    }
}

pub(super) fn queue_rows(
    origin_x: u16,
    origin_y: u16,
    rows: &[Line<'static>],
    width: u16,
    skip: usize,
) {
    for (index, line) in rows.iter().enumerate().skip(skip) {
        queue_line(origin_x, origin_y.saturating_add(index as u16), line, width);
    }
}

fn queue_line(origin_x: u16, y: u16, line: &Line<'_>, width: u16) {
    let mut column = 0u16;
    for span in &line.spans {
        if column >= width {
            break;
        }
        let text = span.content.as_ref();
        let room = width - column;
        let visible = clip_cells(text, room);
        if let Some(url) = lookup(&visible).or_else(|| path_url(&visible)) {
            let shown = strip_marks(&visible);
            if !shown.is_empty() {
                place(origin_x.saturating_add(column), y, &shown, &url);
            }
        }
        column = column.saturating_add(UnicodeWidthStr::width(text) as u16);
    }
}

fn clip_cells(text: &str, width: u16) -> String {
    let mut out = String::new();
    let mut used = 0u16;
    for ch in text.chars() {
        let cell = UnicodeWidthChar::width(ch).unwrap_or(0) as u16;
        if used.saturating_add(cell) > width {
            break;
        }
        out.push(ch);
        used = used.saturating_add(cell);
    }
    out
}

fn lookup(label: &str) -> Option<String> {
    let id = decode_id(label)?;
    LINKS.with(|map| map.borrow().get(&id).cloned())
}

pub(super) fn place(x: u16, y: u16, text: &str, url: &str) {
    if let Some(sequence) = hyperlink_sequence(url, text) {
        QUEUE.with(|queue| queue.borrow_mut().push((x, y, sequence)));
    }
}

pub(super) fn link_output_allowed(tty: bool, term: &str) -> bool {
    tty && !term.is_empty() && term != "dumb" && term != "conhost"
}

pub(super) fn drain_overlay(allow: bool) -> Vec<u8> {
    let queued = QUEUE.with(|queue| std::mem::take(&mut *queue.borrow_mut()));
    if !allow {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (x, y, sequence) in queued {
        let mut text = String::new();
        let _ = crossterm::cursor::MoveTo(x, y).write_ansi(&mut text);
        out.extend(text.into_bytes());
        out.extend(sequence.bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::text::Span;

    #[test]
    fn osc8_sanitizes_control_chars_and_emits_valid_hyperlink_sequences() {
        let sequence = hyperlink_sequence("https://example.com/docs", "docs").unwrap();
        assert!(sequence.starts_with("\u{1b}]8;;https://example.com/docs\u{1b}\\"));
        assert!(sequence.contains("docs"));
        assert!(sequence.ends_with("\u{1b}]8;;\u{1b}\\"));
        let file = path_url(" /tmp/clat.rs ").unwrap();
        let linked = hyperlink_sequence(&file, "/tmp/clat.rs").unwrap();
        assert!(linked.contains("file:///tmp/clat.rs"));
        assert!(hyperlink_sequence("https://bad\n.example", "x").is_none());
        assert!(hyperlink_sequence("https://bad\u{1b}7m.example", "x").is_none());
        assert!(hyperlink_sequence("https://bad\u{7}.example", "x").is_none());
        assert!(sanitize_url("https://ok.example").is_some());
    }

    #[test]
    fn osc8_keeps_distinct_targets_and_skips_plain_text_sticky_and_dumb() {
        let first = stamp_link("docs", "https://a.example/one");
        let second = stamp_link("docs", "https://b.example/two");
        assert_ne!(lookup(&first).as_deref(), lookup(&second).as_deref());
        assert!(lookup("docs").is_none());
        let rows = vec![
            Line::from(Span::raw(first.clone())),
            Line::from(Span::raw("docs")),
            Line::from(Span::raw(second)),
        ];
        queue_rows(1, 4, &rows, 80, 2);
        let bytes = String::from_utf8(drain_overlay(true)).unwrap();
        assert!(bytes.contains("https://b.example/two"), "{bytes}");
        assert!(!bytes.contains("https://a.example/one"), "{bytes}");
        assert!(!link_output_allowed(true, "dumb"));
        assert!(!link_output_allowed(true, "conhost"));
        assert!(!link_output_allowed(true, ""));
        assert!(!link_output_allowed(false, "xterm-256color"));
        assert!(link_output_allowed(true, "xterm-256color"));
        let wide = stamp_link("abcdefghij", "https://clip.example");
        queue_rows(0, 0, &[Line::from(Span::raw(wide))], 4, 0);
        let clipped = String::from_utf8(drain_overlay(true)).unwrap();
        assert!(clipped.contains("abcd"), "{clipped}");
        assert!(!clipped.contains("efgh"), "{clipped}");
        queue_rows(
            0,
            0,
            &[Line::from(Span::raw(stamp_link("z", "https://z.example")))],
            8,
            0,
        );
        assert!(drain_overlay(false).is_empty());
    }
}
