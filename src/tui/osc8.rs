//! Links belong to a rendered item. Keep destinations out of display and clipboard text.
use ratatui::{buffer::Buffer, layout::Rect, style::Style, text::Line};
use std::{cell::RefCell, collections::BTreeMap, sync::Arc};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Debug)]
pub(super) struct LinkRun {
    row: usize,
    column: usize,
    text: String,
    target: Arc<str>,
}

thread_local! {
    static CAPTURE: RefCell<Option<Vec<Arc<str>>>> = const { RefCell::new(None) };
    static QUEUE: RefCell<Vec<LinkRun>> = const { RefCell::new(Vec::new()) };
}

// A temporary underline color travels through ordinary Markdown wrapping. It is
// removed before the rows enter the item cache. No synthetic text enters a span.
pub(super) fn link_style(url: &str, style: Style) -> Style {
    CAPTURE.with_borrow_mut(|slot| {
        let Some(targets) = slot else { return style };
        let Some(url) = sanitize_url(url) else {
            return style;
        };
        let index = targets.len();
        if index >= 1 << 24 {
            return style;
        }
        targets.push(url.into());
        super::theme::tag_link_span(style, index)
    })
}

pub(super) fn capture(
    render: impl FnOnce() -> Vec<Line<'static>>,
) -> (Vec<Line<'static>>, Vec<LinkRun>) {
    CAPTURE.set(Some(Vec::new()));
    let mut lines = render();
    let targets = CAPTURE.take().unwrap_or_default();
    let mut links = Vec::new();
    for (row, line) in lines.iter_mut().enumerate() {
        let mut column = 0;
        for span in &mut line.spans {
            if let Some(target) =
                super::theme::link_span_tag(span.style).and_then(|tag| targets.get(tag))
            {
                span.style.underline_color = None;
                links.push(LinkRun {
                    row,
                    column,
                    text: span.content.to_string(),
                    target: target.clone(),
                });
            }
            column += span.width();
        }
    }
    (lines, links)
}

pub(super) fn begin_frame() {
    QUEUE.with_borrow_mut(Vec::clear);
}

pub(super) fn queue_item(runs: &[LinkRun], start: usize, view: usize, area: Rect, skip: usize) {
    QUEUE.with_borrow_mut(|queue| {
        for run in runs {
            let Some(y) = (start + run.row).checked_sub(view) else {
                continue;
            };
            if y < skip || y >= usize::from(area.height) || run.column >= usize::from(area.width) {
                continue;
            }
            let mut width = 0;
            let text: String = run
                .text
                .graphemes(true)
                .take_while(|g| {
                    width += g.width();
                    run.column + width <= usize::from(area.width)
                })
                .collect();
            if !text.is_empty() {
                queue.push(LinkRun {
                    row: usize::from(area.y) + y,
                    column: usize::from(area.x) + run.column,
                    text,
                    target: run.target.clone(),
                });
            }
        }
    });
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

pub(super) fn queue_path(area: Rect, row: usize, line: &Line<'_>, path: &std::path::Path) {
    let Ok(url) = url::Url::from_file_path(path) else {
        return;
    };
    // The tool renderer places the semantic target in the last non-chevron span.
    let Some((index, span)) = line
        .spans
        .iter()
        .enumerate()
        .rev()
        .find(|(_, s)| !matches!(s.content.trim(), "›" | "▾" | ">" | "v"))
    else {
        return;
    };
    let target = span.content.trim_start();
    if target.is_empty() {
        return;
    }
    let column = line.spans[..index].iter().map(|s| s.width()).sum::<usize>()
        + span.content[..span.content.len() - target.len()].width();
    let run = LinkRun {
        row,
        column,
        text: target.to_owned(),
        target: url.as_str().into(),
    };
    queue_item(&[run], 0, 0, area, 0);
}

type Targets = BTreeMap<(u16, u16), (Arc<str>, ratatui::buffer::Cell)>;
thread_local! { static LAST: RefCell<Targets> = const { RefCell::new(BTreeMap::new()) }; }

pub(super) fn drain_overlay(
    buffer: &Buffer,
    invalidate: bool,
    allow: bool,
) -> std::io::Result<Vec<u8>> {
    use ratatui::backend::{Backend, CrosstermBackend};
    use std::io::Write;
    let mut current = Targets::new();
    for run in QUEUE.take().into_iter().filter(|_| allow) {
        let mut x = run.column as u16;
        for g in run.text.graphemes(true) {
            let at = (x, run.row as u16);
            if let Some(cell) = buffer.cell(at).filter(|cell| cell.symbol() == g) {
                current.insert(at, (run.target.clone(), cell.clone()));
            }
            x = x.saturating_add(g.width() as u16);
        }
    }
    let previous = LAST.replace(current.clone());
    let mut bytes = Vec::new();
    for (at, target) in previous
        .iter()
        .filter(|(p, _)| !current.contains_key(p))
        .map(|(p, _)| (p, None))
        .chain(
            current
                .iter()
                .filter(|(p, t)| invalidate || previous.get(p) != Some(t))
                .map(|(p, (url, _))| (p, Some(url))),
        )
    {
        let Some(cell) = buffer.cell(*at) else {
            continue;
        };
        if let Some(url) = target {
            write!(bytes, "\x1b]8;;{url}\x1b\\")?;
        } else {
            bytes.extend_from_slice(b"\x1b]8;;\x1b\\");
        }
        CrosstermBackend::new(&mut bytes).draw(std::iter::once((at.0, at.1, cell)))?;
        bytes.extend_from_slice(b"\x1b]8;;\x1b\\");
    }
    Ok(bytes)
}
pub(super) fn link_output_allowed(tty: bool, term: &str) -> bool {
    tty && !term.is_empty() && term != "dumb" && term != "conhost"
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::widgets::{Paragraph, Widget};
    #[test]
    fn osc8_keeps_distinct_targets_and_skips_plain_text_sticky_and_dumb() {
        let (rows, links) =
            capture(|| crate::tui::markdown::render_markdown("[abcdef](https://one)", 3));
        let area = Rect::new(0, 0, 3, 2);
        let mut buf = Buffer::empty(area);
        Paragraph::new(rows).render(area, &mut buf);
        buf[(1, 1)].set_symbol("X");
        queue_item(&links, 0, 0, area, 1);
        drain_overlay(&buf, true, true).unwrap();
        LAST.with_borrow(|map| {
            assert_eq!(map.len(), 2);
            assert!(!map.contains_key(&(1, 1)));
            assert_eq!(map[&(2, 1)].0.as_ref(), "https://one");
        });
        assert!(!link_output_allowed(true, "dumb"));
    }

    #[test]
    fn osc8_sanitizes_control_chars_and_emits_valid_hyperlink_sequences() {
        for bad in ["a\x1bb", "a\x07b", "a\nb"] {
            assert!(sanitize_url(bad).is_none());
        }
        let (rows, links) = capture(|| {
            crate::tui::markdown::render_markdown(
                "[docs](https://one) docs [docs](https://two)",
                80,
            )
        });
        assert_eq!(rows[0].to_string(), "docs docs docs");
        let area = Rect::new(0, 0, 80, 1);
        let mut buf = Buffer::empty(area);
        Paragraph::new(rows).render(area, &mut buf);
        queue_item(&links, 0, 0, area, 0);
        let bytes = String::from_utf8(drain_overlay(&buf, true, true).unwrap()).unwrap();
        assert!(bytes.contains("\x1b]8;;https://one\x1b\\") && bytes.contains("https://two"));
        queue_item(&links, 0, 0, area, 0);
        assert!(drain_overlay(&buf, false, true).unwrap().is_empty());
        assert!(!drain_overlay(&buf, false, true).unwrap().is_empty());
        assert!(!link_output_allowed(true, "dumb"));
    }
}
