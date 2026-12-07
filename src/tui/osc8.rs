//! Links belong to a rendered item. Keep destinations out of display and clipboard text.
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::Style,
    text::{Line, Span},
};
use std::{cell::RefCell, collections::BTreeMap, ops::Range, path::PathBuf, sync::Arc};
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
    static LINK_ROOT: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static OCCLUDED: RefCell<Vec<Rect>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn set_link_root(root: Option<PathBuf>) {
    LINK_ROOT.with_borrow_mut(|slot| *slot = root);
}

/// 标记浮层遮挡区域：该区域内的底层链接不再触发悬停、命中或 OSC 8 输出。
pub(super) fn occlude_rect(rect: Rect) {
    if !rect.is_empty() {
        OCCLUDED.with_borrow_mut(|rects| rects.push(rect));
    }
}

fn is_occluded(column: u16, row: u16) -> bool {
    OCCLUDED.with_borrow(|rects| rects.iter().any(|rect| rect.contains((column, row).into())))
}

// A temporary underline color travels through ordinary Markdown wrapping. It is
// removed before the rows enter the item cache. No synthetic text enters a span.
pub(super) fn link_style(url: &str, style: Style) -> Style {
    CAPTURE.with_borrow_mut(|slot| {
        let Some(targets) = slot else { return style };
        let Some(url) = link_url(url) else {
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

/// Web address, or a file that exists. Relative files stay inside the project.
pub(super) fn link_url(raw: &str) -> Option<String> {
    if let Some(url) = sanitize_url(raw) {
        return Some(url.to_owned());
    }
    file_link_url(raw)
}

pub(super) fn capture(
    render: impl FnOnce() -> Vec<Line<'static>>,
) -> (Vec<Line<'static>>, Vec<LinkRun>) {
    CAPTURE.set(Some(Vec::new()));
    let mut lines = render();
    for line in &mut lines {
        tag_plain_links(line);
    }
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
    OCCLUDED.with_borrow_mut(Vec::clear);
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
pub(super) fn sanitize_url(raw: &str) -> Option<&str> {
    (web_scheme(raw).is_some()
        && !raw.chars().any(|ch| ch.is_control() || ch.is_whitespace())
        && url::Url::parse(raw).is_ok_and(|url| url.host().is_some()))
    .then_some(raw)
}

fn web_scheme(text: &str) -> Option<usize> {
    ["https://", "http://"].into_iter().find_map(|scheme| {
        text.get(..scheme.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(scheme))
            .then_some(scheme.len())
    })
}

pub(super) fn bare_url(text: &str) -> Option<&str> {
    let scheme = web_scheme(text)?;
    let mut parens = 0usize;
    let mut brackets = 0usize;
    let end = text
        .char_indices()
        .skip(scheme)
        .find_map(|(index, ch)| {
            match ch {
                '(' => parens += 1,
                ')' if parens > 0 => parens -= 1,
                '[' => brackets += 1,
                ']' if brackets > 0 => brackets -= 1,
                ch if ch.is_whitespace()
                    || ch.is_control()
                    || "<>\"'`\\{}|)]，。；：！？、（）【】《》“”‘’…".contains(ch) =>
                {
                    return Some(index);
                }
                _ => {}
            }
            None
        })
        .unwrap_or(text.len());
    sanitize_url(text[..end].trim_end_matches(['.', ',', ';', ':', '!', '?']))
}

/// 行内代码路径转文件链接（要求含路径分隔符或扩展名，并校验文件真实存在）。
pub(super) fn code_file_link_url(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty()
        || raw.contains("://")
        || (!raw.contains('/') && !raw.contains('\\') && !raw.contains('.'))
    {
        return None;
    }
    file_link_url(raw)
}

/// 将 `file://` 链接还原为本地文件路径。
pub(super) fn file_path_from_url(raw: &str) -> Option<PathBuf> {
    let url = url::Url::parse(raw).ok()?;
    (url.scheme() == "file")
        .then(|| url.to_file_path().ok())
        .flatten()
}

fn plain_links(text: &str) -> Vec<Range<usize>> {
    let mut end = 0;
    let mut url_ranges: Vec<Range<usize>> =
        text.match_indices("://")
            .filter_map(|(delimiter, _)| {
                let start = [5, 4].into_iter().find_map(|len| {
                    let start = delimiter.checked_sub(len)?;
                    let tail = text.get(start..)?;
                    let boundary = text[..start].chars().next_back().is_none_or(|ch| {
                        !ch.is_ascii_alphanumeric() && !matches!(ch, '+' | '-' | '.')
                    });
                    (start >= end && boundary && web_scheme(tail) == Some(len + 3)).then_some(start)
                })?;
                end = start + bare_url(&text[start..])?.len();
                Some(start..end)
            })
            .collect();
    if text.contains('/') {
        let file_ranges = bare_file_links(text, &url_ranges);
        if !file_ranges.is_empty() {
            url_ranges.extend(file_ranges);
            url_ranges.sort_by_key(|range| range.start);
        }
    }
    url_ranges
}

fn is_path_delimiter(ch: char) -> bool {
    ch.is_whitespace()
        || ch.is_control()
        || "<>\"'`\\{}|()[]，。；：！？、（）【】《》“”‘’…".contains(ch)
}

fn looks_like_bare_file_candidate(candidate: &str) -> bool {
    let stripped = strip_line_col_suffix(candidate);
    if stripped.contains("://") || !stripped.contains('/') {
        return false;
    }
    if let Some(rest) = stripped
        .strip_prefix("~/")
        .or_else(|| stripped.strip_prefix('/'))
    {
        let mut parts = rest.split('/').filter(|part| !part.is_empty());
        return parts.next().is_some() && parts.next().is_some();
    }
    let Some((_, last)) = stripped.rsplit_once('/') else {
        return false;
    };
    let Some((stem, ext)) = last.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty() && !ext.is_empty() && ext.chars().all(|ch| ch.is_ascii_alphanumeric())
}

fn bare_file_links(text: &str, url_ranges: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut token_start = None;
    let mut push_token = |start: usize, end: usize| {
        let slice = &text[start..end];
        let trimmed = slice.trim_end_matches(['.', ',', ';', ':', '!', '?']);
        let trimmed_end = start + trimmed.len();
        if trimmed.is_empty()
            || url_ranges
                .iter()
                .any(|range| start < range.end && range.start < trimmed_end)
            || !looks_like_bare_file_candidate(trimmed)
        {
            return;
        }
        if file_link_url(trimmed).is_some() {
            out.push(start..trimmed_end);
        }
    };
    for (idx, ch) in text.char_indices() {
        if is_path_delimiter(ch) {
            if let Some(start) = token_start.take() {
                push_token(start, idx);
            }
        } else if token_start.is_none() {
            token_start = Some(idx);
        }
    }
    if let Some(start) = token_start {
        push_token(start, text.len());
    }
    out
}

pub(super) fn tag_plain_links(line: &mut Line<'static>) {
    if !CAPTURE.with_borrow(Option::is_some)
        || !line
            .spans
            .iter()
            .any(|span| span.content.contains(':') || span.content.contains('/'))
    {
        return;
    }
    // Span's Display flattens line breaks. Match byte offsets against the same
    // raw content used to measure each span, including embedded CR/LF.
    let text: String = line
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    let mut offset = 0;
    let existing: Vec<_> = line
        .spans
        .iter()
        .filter_map(|span| {
            let start = offset;
            offset += span.content.len();
            super::theme::link_span_tag(span.style).map(|_| start..offset)
        })
        .collect();
    let mut links = plain_links(&text)
        .into_iter()
        .filter(|candidate| {
            !text[candidate.end..].starts_with('…')
                && !existing
                    .iter()
                    .any(|range| candidate.start < range.end && range.start < candidate.end)
        })
        .peekable();
    if links.peek().is_none() {
        return;
    }
    let mut offset = 0;
    line.spans = std::mem::take(&mut line.spans)
        .into_iter()
        .flat_map(|span| {
            let end = offset + span.content.len();
            let start = offset;
            offset = end;
            let mut cursor = start;
            let mut result = Vec::new();
            while let Some(range) = links.peek().filter(|range| range.start < end) {
                let from = range.start.max(cursor);
                let to = range.end.min(end);
                if cursor < from {
                    result.push(Span::styled(text[cursor..from].to_owned(), span.style));
                }
                if from < to {
                    let mut style = super::theme::style(super::theme::Role::Link);
                    if let Some(bg) = span.style.bg {
                        style = style.bg(bg);
                    }
                    result.push(Span::styled(
                        text[from..to].to_owned(),
                        link_style(&text[range.clone()], style),
                    ));
                }
                cursor = to;
                if range.end > end {
                    break;
                }
                links.next();
            }
            if cursor < end {
                result.push(Span::styled(text[cursor..end].to_owned(), span.style));
            }
            result
        })
        .collect();
}

pub(super) fn wrap_plain(text: &str, width: usize, style: Style) -> Vec<Line<'static>> {
    if !text.contains("://") && !text.contains('/') {
        return super::popup::wrap_text(text, width)
            .into_iter()
            .map(|line| Line::styled(line, style))
            .collect();
    }
    text.split('\n')
        .flat_map(|text| {
            let mut line = Line::styled(text.to_owned(), style);
            tag_plain_links(&mut line);
            super::popup::wrap_dialog_line(line, width)
        })
        .collect()
}

pub(super) fn queue_plain_row(area: Rect, row: usize, line: &Line<'static>) {
    if !line
        .spans
        .iter()
        .any(|span| span.content.contains(':') || span.content.contains('/'))
    {
        return;
    }
    let (_, runs) = capture(|| vec![line.clone()]);
    queue_item(&runs, row, 0, area, 0);
}

pub(super) fn visible_links(buffer: &Buffer) -> Vec<(Rect, Arc<str>)> {
    QUEUE.with_borrow(|runs| {
        runs.iter()
            .filter(|run| web_scheme(&run.target).is_some() || run.target.starts_with("file://"))
            .flat_map(|run| {
                let row = run.row as u16;
                let mut column = run.column as u16;
                let mut visible: Vec<(Rect, Arc<str>)> = Vec::new();
                for glyph in run.text.graphemes(true) {
                    let width = glyph.width() as u16;
                    if width > 0
                        && !is_occluded(column, row)
                        && buffer
                            .cell((column, row))
                            .is_some_and(|cell| cell.symbol() == glyph)
                    {
                        if let Some((rect, _)) = visible
                            .last_mut()
                            .filter(|(rect, _)| rect.right() == column)
                        {
                            rect.width = rect.width.saturating_add(width);
                        } else {
                            visible.push((Rect::new(column, row, width, 1), run.target.clone()));
                        }
                    }
                    column = column.saturating_add(width);
                }
                visible
            })
            .collect()
    })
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
            if !is_occluded(at.0, at.1)
                && let Some(cell) = buffer.cell(at).filter(|cell| cell.symbol() == g)
            {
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

fn strip_trailing_colon_digits(value: &str) -> Option<&str> {
    let (head, tail) = value.rsplit_once(':')?;
    (!head.is_empty() && !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()))
        .then_some(head)
}

/// 剥离路径末尾的 `:line` 或 `:line:col` 定位后缀（保留 Windows 盘符冒号）。
fn strip_line_col_suffix(raw: &str) -> &str {
    let once = strip_trailing_colon_digits(raw).unwrap_or(raw);
    strip_trailing_colon_digits(once).unwrap_or(once)
}

fn resolve_file_candidate(raw: &str) -> Option<PathBuf> {
    if let Ok(url) = url::Url::parse(raw)
        && url.scheme() == "file"
    {
        return url.to_file_path().ok();
    }
    if raw.contains("://") {
        return None;
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
        return Some(lexical_normalize(&PathBuf::from(home).join(rest)));
    }
    let path = std::path::Path::new(raw);
    if path.is_absolute() {
        return Some(path.to_path_buf());
    }
    let root = LINK_ROOT.with_borrow(|root| root.clone())?;
    let joined = lexical_normalize(&root.join(path));
    joined
        .starts_with(lexical_normalize(&root))
        .then_some(joined)
}

fn file_link_url(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty()
        || raw.starts_with('#')
        || raw.chars().any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return None;
    }
    let stripped = strip_line_col_suffix(raw);
    let path = [raw, stripped]
        .into_iter()
        .find_map(|candidate| resolve_file_candidate(candidate).filter(|path| path.is_file()))?;
    url::Url::from_file_path(&path)
        .ok()
        .map(|url| url.to_string())
}

fn lexical_normalize(path: &std::path::Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub(super) fn link_output_allowed(tty: bool, term: &str) -> bool {
    tty && !term.is_empty() && term != "dumb" && term != "conhost"
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::widgets::{Paragraph, Widget};
    #[test]
    fn osc8_multiline_spans_preserve_raw_byte_offsets() {
        let url = "https://example.test/full";
        // 100 CRLF pairs plus 89 LF is the 289 bytes Span's Display drops.
        // The scheme still has a boundary, so the old walk slices past the end.
        let tail = format!("{}{}", "\r\n".repeat(100), "\n".repeat(89));
        let body = format!("see {url}{tail}");
        let (rows, links) = capture(|| vec![Line::from(Span::raw(body.clone()))]);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].text, url);
        assert_eq!(links[0].target.as_ref(), url);
        let raw: String = rows[0]
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert_eq!(raw, body);

        // The line break is the only boundary before the scheme.
        let prefix = "第一行\r\nsecond line\n";
        let (rows, links) = capture(|| vec![Line::from(vec![Span::raw(prefix), Span::raw(url)])]);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].text, url);
        assert_eq!(links[0].target.as_ref(), url);
        let raw: String = rows[0]
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert_eq!(raw, format!("{prefix}{url}"));
    }

    #[test]
    fn osc8_plain_url_wraps_to_one_full_target() {
        let url = "https://example.com/docs/very-long_path?from=tui";
        let text = format!("中文 （{url}）。");
        let (_, links) = capture(|| crate::tui::markdown::render_markdown(&text, 15));
        assert!(links.len() > 1);
        assert!(links.iter().all(|link| link.target.as_ref() == url));
        assert_eq!(
            links
                .iter()
                .map(|link| link.text.as_str())
                .collect::<String>(),
            url
        );
    }

    #[test]
    fn osc8_bare_urls_skip_punctuation_and_do_not_override_explicit_targets() {
        let (_, links) = capture(|| {
            crate::tui::markdown::render_markdown(
                "https://one.test/a(b), [https://label.test](https://real.test/)，[unsafe](javascript:alert(1))",
                100,
            )
        });
        assert_eq!(
            links
                .iter()
                .map(|link| link.target.as_ref())
                .collect::<Vec<_>>(),
            ["https://one.test/a(b)", "https://real.test/"]
        );
    }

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

    #[test]
    fn file_link_stays_inside_the_project_and_requires_a_real_file() {
        let root = std::env::temp_dir().join(format!("clat-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(root.join("docs/notes.md"), b"x").unwrap();
        set_link_root(Some(root.clone()));
        let url = link_url("docs/notes.md").expect("project file");
        assert!(
            url.starts_with("file://") && url.ends_with("/docs/notes.md"),
            "{url}"
        );
        assert!(link_url("../notes.md").is_none());
        assert!(link_url("docs").is_none(), "a directory is not a link");
        assert_eq!(link_url(&url).as_deref(), Some(url.as_str()));
        set_link_root(None);
        assert!(link_url("docs/notes.md").is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn bare_and_inline_code_file_paths_link_real_files_only_and_honor_occlusion() {
        let root = std::env::temp_dir().join(format!("clat-bare-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("docs/research")).unwrap();
        std::fs::write(root.join("docs/research/README.md"), b"# Notes").unwrap();
        std::fs::write(root.join("Cargo.toml"), b"[package]").unwrap();
        set_link_root(Some(root.clone()));

        let text = "写入 docs/research/README.md，排除 session/fork 与 /mem，以及 `Cargo.toml` 和 `docs/research/README.md:3`。";
        let (rows, links) = capture(|| crate::tui::markdown::render_markdown(text, 120));
        let targets: Vec<&str> = links.iter().map(|link| link.target.as_ref()).collect();
        assert_eq!(
            targets.len(),
            3,
            "only real files become links: {targets:?}"
        );
        assert!(targets[0].ends_with("/docs/research/README.md"));
        assert!(targets[1].ends_with("/Cargo.toml"));
        assert!(targets[2].ends_with("/docs/research/README.md"));

        // 遮挡矩形内不得暴露可见链接或 OSC 8 序列。
        let area = Rect::new(0, 0, 120, rows.len() as u16);
        let mut buf = Buffer::empty(area);
        Paragraph::new(rows).render(area, &mut buf);
        begin_frame();
        queue_item(&links, 0, 0, area, 0);
        let before = visible_links(&buf);
        assert_eq!(before.len(), 3);
        occlude_rect(before[0].0);
        let after = visible_links(&buf);
        assert_eq!(after.len(), 2, "occluded link must be masked out");

        begin_frame();
        set_link_root(None);
        let _ = std::fs::remove_dir_all(root);
    }
}
