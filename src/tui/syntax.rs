use super::theme;
use std::ops::Range;

pub(super) fn highlight_cache_key(rev: u64, width: u16) -> (u64, u16, u8) {
    (rev, width, theme::current_mode() as u8)
}

struct SyntectThemes {
    night: syntect::highlighting::Theme,
    day: syntect::highlighting::Theme,
    tokyo: syntect::highlighting::Theme,
}

fn syntax_set() -> &'static syntect::parsing::SyntaxSet {
    static SET: std::sync::OnceLock<syntect::parsing::SyntaxSet> = std::sync::OnceLock::new();
    SET.get_or_init(syntect::parsing::SyntaxSet::load_defaults_nonewlines)
}

fn themes() -> &'static SyntectThemes {
    static THEMES: std::sync::OnceLock<SyntectThemes> = std::sync::OnceLock::new();
    THEMES.get_or_init(|| SyntectThemes {
        night: load_theme(include_bytes!("assets/clat-night.tmTheme")),
        day: load_theme(include_bytes!("assets/clat-day.tmTheme")),
        tokyo: load_theme(include_bytes!("assets/tokyo-night.tmTheme")),
    })
}

fn load_theme(bytes: &[u8]) -> syntect::highlighting::Theme {
    syntect::highlighting::ThemeSet::load_from_reader(&mut std::io::Cursor::new(bytes))
        .expect("syntax theme")
}

fn active_theme() -> &'static syntect::highlighting::Theme {
    let loaded = themes();
    match theme::current_mode() {
        theme::ThemeMode::Light => &loaded.day,
        theme::ThemeMode::TokyoNight => &loaded.tokyo,
        _ => &loaded.night,
    }
}

pub(super) struct SyntectHighlighter {
    lang: String,
    key: (u64, u16, u8),
    rows: usize,
    inner: Option<syntect::easy::HighlightLines<'static>>,
}

impl SyntectHighlighter {
    pub(super) fn new(lang: &str) -> Self {
        Self {
            lang: lang.to_owned(),
            key: highlight_cache_key(0, 0),
            rows: 0,
            inner: None,
        }
    }

    pub(super) fn paint(&mut self, line: &str) -> Vec<ratatui::text::Span<'static>> {
        match self.scan(line) {
            Some(parts) => parts
                .into_iter()
                .map(|(style, text)| styled_span(style, text))
                .collect(),
            None => vec![plain_code(line)],
        }
    }

    /// 返回逐段的全彩样式与输入字节范围；降级（超长行、超 2000 行、未知语言）时返回单段默认样式，
    /// 供 Diff 把语法前景色叠加到增删底色上。
    pub(super) fn ranges(&mut self, line: &str) -> Vec<(ratatui::style::Style, Range<usize>)> {
        let Some(parts) = self.scan(line) else {
            return vec![(ratatui::style::Style::default(), 0..line.len())];
        };
        let mut pos = 0;
        parts
            .into_iter()
            .map(|(style, text)| {
                let end = pos + text.len();
                let range = pos..end;
                pos = end;
                (styled_span(style, text).style, range)
            })
            .collect()
    }

    fn scan<'l>(&mut self, line: &'l str) -> Option<Vec<(syntect::highlighting::Style, &'l str)>> {
        self.rows += 1;
        if self.rows > 2000 || line.len() > 4096 || self.lang.is_empty() {
            return None;
        }
        let key = highlight_cache_key(0, 0);
        if key != self.key {
            self.inner = None;
            self.key = key;
        }
        let set = syntax_set();
        let theme = active_theme();
        let engine = self.inner.get_or_insert_with(|| {
            let syntax = set
                .find_syntax_by_token(&self.lang)
                .or_else(|| set.find_syntax_by_extension(&self.lang))
                .unwrap_or_else(|| set.find_syntax_plain_text());
            syntect::easy::HighlightLines::new(syntax, theme)
        });
        engine.highlight_line(line, set).ok()
    }
}

fn plain_code(line: &str) -> ratatui::text::Span<'static> {
    ratatui::text::Span::styled(line.to_owned(), theme::style(theme::Role::Code))
}

struct ScanState {
    highlight: syntect::highlighting::HighlightState,
    parse: syntect::parsing::ParseState,
}

impl Clone for ScanState {
    fn clone(&self) -> Self {
        Self {
            highlight: self.highlight.clone(),
            parse: self.parse.clone(),
        }
    }
}

struct FenceSlot {
    lang: String,
    theme: (u8, theme::ColorLevel),
    prefix: Vec<String>,
    prefix_spans: Vec<Vec<ratatui::text::Span<'static>>>,
    after_prefix: ScanState,
    last_line: String,
    last_spans: Vec<ratatui::text::Span<'static>>,
    after_last: ScanState,
}

impl FenceSlot {
    fn rows(&self) -> Vec<Vec<ratatui::text::Span<'static>>> {
        let mut rows = self.prefix_spans.clone();
        rows.push(self.last_spans.clone());
        rows
    }
}

thread_local! {
    static FENCE_CACHE: std::cell::RefCell<std::collections::VecDeque<FenceSlot>> =
        const { std::cell::RefCell::new(std::collections::VecDeque::new()) };
    #[cfg(test)]
    static HIGHLIGHT_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(super) fn reset_highlight_calls() {
    HIGHLIGHT_CALLS.set(0);
}

#[cfg(test)]
pub(super) fn highlight_calls() -> usize {
    HIGHLIGHT_CALLS.get()
}

pub(super) fn paint_cached_fence(
    lang: &str,
    lines: &[String],
) -> Vec<Vec<ratatui::text::Span<'static>>> {
    if lines.is_empty() {
        return Vec::new();
    }
    if fence_is_plain(lang, lines) {
        return lines.iter().map(|line| vec![plain_code(line)]).collect();
    }
    let theme_key = (theme::current_mode() as u8, theme::level());
    let prefix = &lines[..lines.len() - 1];
    let last = lines.last().expect("fence line");
    if let Some(rows) = cached_rows(lang, theme_key, prefix, last) {
        return rows;
    }
    if let Some(rows) = retouch_last(lang, theme_key, prefix, last) {
        return rows;
    }
    if let Some(rows) = extend_fence(lang, theme_key, prefix, last) {
        return rows;
    }
    scan_fence(lang, theme_key, lines)
}

fn fence_is_plain(lang: &str, lines: &[String]) -> bool {
    lang.is_empty() || lines.len() > 2000 || lines.iter().any(|line| line.len() > 4096)
}

fn cached_rows(
    lang: &str,
    theme_key: (u8, theme::ColorLevel),
    prefix: &[String],
    last: &str,
) -> Option<Vec<Vec<ratatui::text::Span<'static>>>> {
    FENCE_CACHE.with(|cell| {
        cell.borrow()
            .iter()
            .rev()
            .find(|slot| slot_prefix(slot, lang, theme_key, prefix) && slot.last_line == last)
            .map(|slot| slot.rows())
    })
}

fn slot_prefix(
    slot: &FenceSlot,
    lang: &str,
    theme_key: (u8, theme::ColorLevel),
    prefix: &[String],
) -> bool {
    slot.lang == lang && slot.theme == theme_key && slot.prefix == prefix
}

fn retouch_last(
    lang: &str,
    theme_key: (u8, theme::ColorLevel),
    prefix: &[String],
    last: &str,
) -> Option<Vec<Vec<ratatui::text::Span<'static>>>> {
    let (after_prefix, prefix_spans) = FENCE_CACHE.with(|cell| {
        cell.borrow()
            .iter()
            .rev()
            .find(|slot| slot_prefix(slot, lang, theme_key, prefix))
            .map(|slot| (slot.after_prefix.clone(), slot.prefix_spans.clone()))
    })?;
    let (last_spans, after_last) = highlight_one(lang, Some(after_prefix.clone()), last);
    let mut rows = prefix_spans.clone();
    rows.push(last_spans.clone());
    store_slot(FenceSlot {
        lang: lang.to_owned(),
        theme: theme_key,
        prefix: prefix.to_vec(),
        prefix_spans,
        after_prefix,
        last_line: last.to_owned(),
        last_spans,
        after_last,
    });
    Some(rows)
}

fn extend_fence(
    lang: &str,
    theme_key: (u8, theme::ColorLevel),
    prefix: &[String],
    last: &str,
) -> Option<Vec<Vec<ratatui::text::Span<'static>>>> {
    let (continued, prior_rows) = FENCE_CACHE.with(|cell| {
        cell.borrow()
            .iter()
            .rev()
            .find(|slot| extends(slot, lang, theme_key, prefix))
            .map(|slot| (slot.after_last.clone(), slot.rows()))
    })?;
    let (last_spans, after_new) = highlight_one(lang, Some(continued.clone()), last);
    let mut rows = prior_rows;
    rows.push(last_spans.clone());
    store_slot(FenceSlot {
        lang: lang.to_owned(),
        theme: theme_key,
        prefix: prefix.to_vec(),
        prefix_spans: rows[..rows.len() - 1].to_vec(),
        after_prefix: continued,
        last_line: last.to_owned(),
        last_spans,
        after_last: after_new,
    });
    Some(rows)
}

fn extends(
    slot: &FenceSlot,
    lang: &str,
    theme_key: (u8, theme::ColorLevel),
    prefix: &[String],
) -> bool {
    slot.lang == lang
        && slot.theme == theme_key
        && slot.prefix.len() + 1 == prefix.len()
        && slot
            .prefix
            .iter()
            .zip(prefix)
            .all(|(left, right)| left == right)
        && prefix.last().map(String::as_str) == Some(slot.last_line.as_str())
}

fn scan_fence(
    lang: &str,
    theme_key: (u8, theme::ColorLevel),
    lines: &[String],
) -> Vec<Vec<ratatui::text::Span<'static>>> {
    let mut state = None;
    let mut prefix_spans = Vec::new();
    for line in &lines[..lines.len() - 1] {
        let (spans, next) = highlight_one(lang, state, line);
        prefix_spans.push(spans);
        state = Some(next);
    }
    let after_prefix = state.unwrap_or_else(|| virgin_state(lang));
    let last = lines.last().expect("fence line");
    let (last_spans, after_last) = highlight_one(lang, Some(after_prefix.clone()), last);
    let mut rows = prefix_spans.clone();
    rows.push(last_spans.clone());
    store_slot(FenceSlot {
        lang: lang.to_owned(),
        theme: theme_key,
        prefix: lines[..lines.len() - 1].to_vec(),
        prefix_spans,
        after_prefix,
        last_line: last.clone(),
        last_spans,
        after_last,
    });
    rows
}

const FENCE_CACHE_CAP: usize = 64;

fn store_slot(slot: FenceSlot) {
    FENCE_CACHE.with(|cell| {
        let mut slots = cell.borrow_mut();
        if slots.len() >= FENCE_CACHE_CAP {
            slots.pop_front();
        }
        slots.push_back(slot);
    });
}

fn highlight_one(
    lang: &str,
    state: Option<ScanState>,
    line: &str,
) -> (Vec<ratatui::text::Span<'static>>, ScanState) {
    #[cfg(test)]
    HIGHLIGHT_CALLS.with(|cell| cell.set(cell.get() + 1));
    let syntax = find_syntax(lang);
    let theme = active_theme();
    let mut engine = match state {
        Some(state) => {
            syntect::easy::HighlightLines::from_state(theme, state.highlight, state.parse)
        }
        None => syntect::easy::HighlightLines::new(syntax, theme),
    };
    let spans = match engine.highlight_line(line, syntax_set()) {
        Ok(parts) => parts
            .into_iter()
            .map(|(style, text)| styled_span(style, text))
            .collect(),
        Err(_) => vec![plain_code(line)],
    };
    let (highlight, parse) = engine.state();
    (spans, ScanState { highlight, parse })
}

fn virgin_state(lang: &str) -> ScanState {
    let (highlight, parse) =
        syntect::easy::HighlightLines::new(find_syntax(lang), active_theme()).state();
    ScanState { highlight, parse }
}

fn find_syntax(lang: &str) -> &'static syntect::parsing::SyntaxReference {
    let set = syntax_set();
    set.find_syntax_by_token(lang)
        .or_else(|| set.find_syntax_by_extension(lang))
        .unwrap_or_else(|| set.find_syntax_plain_text())
}

fn styled_span(style: syntect::highlighting::Style, text: &str) -> ratatui::text::Span<'static> {
    let bold = style
        .font_style
        .contains(syntect::highlighting::FontStyle::BOLD);
    let italic = style
        .font_style
        .contains(syntect::highlighting::FontStyle::ITALIC);
    ratatui::text::Span::styled(
        text.to_owned(),
        theme::syntax_style(
            style.foreground.r,
            style.foreground.g,
            style.foreground.b,
            bold,
            italic,
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn syntax_ranges_preserve_exact_utf8_bytes_across_languages_and_multiline_comments() {
        for lang in [
            "rs", "ts", "py", "go", "cpp", "java", "sh", "json", "toml", "yaml", "sql", "html",
            "css", "patch", "",
        ] {
            let mut highlighter = SyntectHighlighter::new(lang);
            for line in ["let 变量 = \"🪐\"; /* 开始", "still here */ foo(0x42);"] {
                let parts = highlighter.ranges(line);
                assert_eq!(
                    parts
                        .iter()
                        .map(|(_, r)| &line[r.clone()])
                        .collect::<String>(),
                    line
                );
            }
        }
    }

    #[test]
    fn syntect_highlights_rust_lifetimes_cjk_and_respects_terminal_and_no_color() {
        let source = "fn borrow<'static>(名: &str) -> &'static str { let 星 = \"🪐\"; }";
        let mut highlighter = SyntectHighlighter::new("rs");
        let spans = highlighter.paint(source);
        let joined: String = spans.iter().map(|span| span.content.as_ref()).collect();
        assert_eq!(joined, source);
        let lifetime = spans
            .iter()
            .find(|span| span.content.contains("'static") || span.content.contains("static"))
            .expect("lifetime token");
        assert_ne!(lifetime.content.as_ref(), source);
        let mode = theme::current_mode();
        let level = theme::level();
        theme::set_mode(theme::ThemeMode::Terminal);
        let terminal: Vec<_> = SyntectHighlighter::new("rs").paint(source);
        assert!(terminal.iter().all(|span| span.style.bg.is_none()));
        assert!(terminal.len() > 1);
        theme::test_color_level(theme::ColorLevel::None);
        let plain = SyntectHighlighter::new("rs").paint(source);
        assert!(
            plain
                .iter()
                .all(|span| span.style.fg.is_none() && span.style.bg.is_none())
        );
        theme::test_color_level(level);
        theme::set_mode(mode);
    }

    #[test]
    fn streaming_fence_does_not_rehighlight_the_stable_prefix() {
        reset_highlight_calls();
        let lines = vec!["fn main() {".to_owned(), "    let x = 1;".to_owned()];
        let first = paint_cached_fence("rs", &lines);
        assert_eq!(joined(&first[0]), "fn main() {");
        reset_highlight_calls();
        let _ = paint_cached_fence("rs", &lines);
        assert_eq!(highlight_calls(), 0);
        let edited = vec!["fn main() {".to_owned(), "    let x = 2;".to_owned()];
        let _ = paint_cached_fence("rs", &edited);
        assert_eq!(highlight_calls(), 1);
        reset_highlight_calls();
        let mut appended = lines.clone();
        appended.push("}".to_owned());
        let _ = paint_cached_fence("rs", &appended);
        assert_eq!(highlight_calls(), 1);
        let long = "a".repeat(4097);
        let plain = paint_cached_fence("rs", &[long]);
        assert_eq!(plain[0][0].content.as_ref().len(), 4097);
        let again = paint_cached_fence("rs", &["fn kept() {}".to_owned()]);
        assert_eq!(joined(&again[0]), "fn kept() {}");
    }

    fn joined(spans: &[ratatui::text::Span<'_>]) -> String {
        spans.iter().map(|span| span.content.as_ref()).collect()
    }
}
