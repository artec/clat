use super::theme;
use ratatui::style::{Modifier, Style};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Token {
    Plain,
    Comment,
    String,
    Number,
    Keyword,
    Type,
    Macro,
    Function,
    Operator,
}
impl Token {
    pub(super) fn style(self) -> Style {
        use Token::*;
        let p = theme::current();
        let s = Style::default();
        match self {
            Plain => s,
            Comment => s.fg(p.gray).add_modifier(if super::glyphs::legacy() {
                Modifier::DIM
            } else {
                Modifier::ITALIC | Modifier::DIM
            }),
            String => s.fg(p.syntax_string),
            Number => s.fg(p.accent_warning),
            Keyword => s.fg(p.syntax_keyword).add_modifier(Modifier::BOLD),
            Type => s.fg(p.accent_model),
            Macro => s.fg(p.accent_plan),
            Function => s.fg(p.accent_brand),
            Operator => s.fg(p.accent_running),
        }
    }
}
pub(super) struct LexState {
    lang: String,
    end: Option<(String, Token, bool)>,
}
pub(super) trait SyntaxHighlighter {
    fn highlight_line(&mut self, line: &str) -> Vec<(Token, Range<usize>)>;
}
impl LexState {
    pub(super) fn new(label: &str) -> Self {
        let lang = match label.to_ascii_lowercase().as_str() {
            "rs" | "rust" => "rust",
            "ts" | "tsx" | "typescript" | "jsx" | "js" | "javascript" => "js",
            "py" | "python" => "py",
            "go" => "go",
            "c" | "h" | "cpp" | "c++" | "cc" | "hpp" => "c",
            "java" | "kotlin" | "kt" | "swift" => "jvm",
            "sh" | "bash" | "zsh" => "sh",
            "json" => "json",
            "toml" => "toml",
            "yaml" | "yml" => "yaml",
            "sql" => "sql",
            "html" | "xml" => "html",
            "css" | "scss" => "css",
            "diff" | "patch" => "diff",
            _ => "",
        };
        Self {
            lang: lang.to_owned(),
            end: None,
        }
    }
    fn delimiter(&self, s: &str) -> Option<(usize, String, Token, bool)> {
        let lang = self.lang.as_str();
        if lang == "html" && s.starts_with("<!--") {
            return Some((4, "-->".into(), Token::Comment, false));
        }
        if s.starts_with("/*") && matches!(lang, "rust" | "c" | "js" | "jvm" | "go" | "sql" | "css")
        {
            return Some((2, "*/".into(), Token::Comment, false));
        }
        if lang == "py" && (s.starts_with("\"\"\"") || s.starts_with("'''")) {
            return Some((3, s[..3].into(), Token::String, true));
        }
        if lang == "rust" && s.starts_with('r') {
            let hashes = s[1..].bytes().take_while(|b| *b == b'#').count();
            if s.as_bytes().get(hashes + 1) == Some(&b'"') {
                return Some((
                    hashes + 2,
                    format!("\"{}", "#".repeat(hashes)),
                    Token::String,
                    false,
                ));
            }
        }
        if s.starts_with(['\'', '"', '\u{60}']) {
            return Some((1, s[..1].into(), Token::String, true));
        }
        None
    }
    fn token(&mut self, s: &str) -> (Token, usize) {
        if let Some((end, kind, escape)) = &self.end {
            let kind = *kind;
            if let Some(n) = closing(s, end, *escape) {
                self.end = None;
                return (kind, n);
            }
            return (kind, s.len());
        }
        let lang = self.lang.as_str();
        if (s.starts_with("//") && matches!(lang, "rust" | "js" | "go" | "c" | "jvm" | "css"))
            || (s.starts_with('#') && matches!(lang, "sh" | "py" | "yaml" | "toml"))
            || (s.starts_with("--") && lang == "sql")
        {
            return (Token::Comment, s.len());
        }
        if lang == "rust" && s.starts_with('\'') {
            return rust_apostrophe(s);
        }
        if lang == "rust" && (s.starts_with("#[") || s.starts_with("#![")) {
            return (Token::Macro, s.find(']').map_or(s.len(), |n| n + 1));
        }
        if let Some((open, end, kind, escape)) = self.delimiter(s) {
            if let Some(length) = closing(&s[open..], &end, escape) {
                return (kind, open + length);
            }
            if open > 1 || (end == "`" && matches!(lang, "js" | "go")) {
                self.end = Some((end, kind, escape));
            }
            return (kind, s.len());
        }
        let ch = s.chars().next().unwrap();
        if ch.is_ascii_digit() {
            return (
                Token::Number,
                s.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'))
                    .unwrap_or(s.len()),
            );
        }
        if ch.is_alphabetic()
            || ch == '_'
            || (ch == '@' && lang == "py")
            || (ch == '#' && matches!(lang, "rust" | "c"))
        {
            let len = ch.len_utf8()
                + s[ch.len_utf8()..]
                    .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .unwrap_or(s.len() - ch.len_utf8());
            let word = &s[..len];
            let next = &s[len..];
            let token = if word.starts_with(['@', '#']) || (lang == "rust" && next.starts_with('!'))
            {
                Token::Macro
            } else if is_keyword(word, lang) {
                Token::Keyword
            } else if ch.is_uppercase() || TYPES.contains(&word) {
                Token::Type
            } else if next.trim_start().starts_with('(') {
                Token::Function
            } else {
                Token::Plain
            };
            return (token, len);
        }
        if ch.is_whitespace() {
            return (
                Token::Plain,
                s.find(|c: char| !c.is_whitespace()).unwrap_or(s.len()),
            );
        }
        let token = if "+-*/=<>!:&|%?".contains(ch) {
            Token::Operator
        } else {
            Token::Plain
        };
        (token, ch.len_utf8())
    }
}
fn rust_apostrophe(s: &str) -> (Token, usize) {
    let rest = &s[1..];
    let char_len = match rest.as_bytes() {
        [b'\\', b'x', a, b, ..] if a.is_ascii_hexdigit() && b.is_ascii_hexdigit() => Some(4),
        [b'\\', b'u', b'{', ..] => rest
            .find('}')
            .filter(|end| {
                let digits = &rest[3..*end];
                !digits.is_empty()
                    && digits.len() <= 6
                    && digits.bytes().all(|b| b.is_ascii_hexdigit())
            })
            .map(|end| end + 1),
        [b'\\', b'n' | b't' | b'r' | b'0' | b'\\' | b'\'' | b'"', ..] => Some(2),
        _ => rest
            .chars()
            .next()
            .filter(|c| !matches!(c, '\'' | '\\'))
            .map(char::len_utf8),
    };
    if let Some(len) = char_len
        && rest.as_bytes().get(len) == Some(&b'\'')
    {
        return (Token::String, len + 2);
    }
    let name = rest.trim_start_matches(|c: char| c.is_alphanumeric() || c == '_');
    (Token::Type, s.len() - name.len())
}
const TYPES: &[&str] = &[
    "bool", "char", "double", "f32", "f64", "float", "i32", "i64", "int", "long", "number", "str",
    "string", "u32", "u64", "usize", "void",
];
fn is_keyword(s: &str, lang: &str) -> bool {
    let extra = match lang {
        "rust" => {
            "as async await crate dyn enum fn impl let match mod move mut pub ref self struct trait unsafe use where"
        }
        "js" => {
            "async await class const export extends from function import interface let new this type var"
        }
        "py" => {
            "and as async await class def elif except from import in is lambda not or pass with yield"
        }
        "go" => {
            "chan const defer fallthrough func go import interface map package range select struct type var"
        }
        "c" | "jvm" => {
            "class const enum extends final fun import inline namespace new override package private protected public static struct template typedef val var virtual"
        }
        "sh" => "case do done elif esac export fi function in local then",
        "sql" => {
            "alter and as by create delete distinct drop from group insert into join limit null on order select set table update values where"
        }
        "html" => "body class div head html id script span style",
        "css" => "color display font margin padding",
        "toml" | "yaml" | "json" => "false null true",
        _ => "",
    };
    let word = if lang == "sql" {
        s.to_ascii_lowercase()
    } else {
        s.to_owned()
    };
    if matches!(lang, "json" | "toml" | "yaml" | "html" | "css" | "diff") {
        return extra.split_ascii_whitespace().any(|k| k == word);
    }
    extra
        .split_ascii_whitespace()
        .chain(
            "break case catch continue else false for if return switch throw true try while"
                .split_ascii_whitespace(),
        )
        .any(|k| k == word)
}
fn closing(s: &str, end: &str, escape: bool) -> Option<usize> {
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if escape && c == '\\' {
            escaped = true;
            continue;
        }
        if s[i..].starts_with(end) {
            return Some(i + end.len());
        }
    }
    None
}
impl SyntaxHighlighter for LexState {
    fn highlight_line(&mut self, line: &str) -> Vec<(Token, Range<usize>)> {
        if self.lang.is_empty() || line.len() > 4096 {
            self.end = None;
            return vec![(Token::Plain, 0..line.len())];
        }
        let mut result: Vec<(Token, Range<usize>)> = Vec::new();
        let mut i = 0;
        while i < line.len() {
            let (kind, n) = self.token(&line[i..]);
            if let Some((prev, range)) = result.last_mut()
                && *prev == kind
            {
                range.end = i + n
            } else {
                result.push((kind, i..i + n))
            }
            i += n;
        }
        result
    }
}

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
    SET.get_or_init(syntect::parsing::SyntaxSet::load_defaults_newlines)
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
        self.rows += 1;
        if self.rows > 2000 || line.len() > 4096 || self.lang.is_empty() {
            return vec![plain_code(line)];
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
        match engine.highlight_line(line, set) {
            Ok(parts) => parts
                .into_iter()
                .map(|(style, text)| styled_span(style, text))
                .collect(),
            Err(_) => vec![plain_code(line)],
        }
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
    theme: u8,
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
        std::cell::RefCell::new(std::collections::VecDeque::new());
    static HIGHLIGHT_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(super) fn reset_highlight_calls() {
    HIGHLIGHT_CALLS.set(0);
}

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
    let theme_key = theme::current_mode() as u8;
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
    theme_key: u8,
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

fn slot_prefix(slot: &FenceSlot, lang: &str, theme_key: u8, prefix: &[String]) -> bool {
    slot.lang == lang && slot.theme == theme_key && slot.prefix == prefix
}

fn retouch_last(
    lang: &str,
    theme_key: u8,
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
    theme_key: u8,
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

fn extends(slot: &FenceSlot, lang: &str, theme_key: u8, prefix: &[String]) -> bool {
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
    theme_key: u8,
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

fn store_slot(slot: FenceSlot) {
    FENCE_CACHE.with(|cell| {
        let mut slots = cell.borrow_mut();
        if slots.len() == 4 {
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
    fn rust_lifetimes_and_unclosed_single_line_strings_do_not_spill() {
        let mut lexer = LexState::new("rust");
        let line = "fn borrow<'a>(a: &'a str) -> &'static str";
        let tokens = lexer.highlight_line(line);
        assert!(
            tokens
                .iter()
                .any(|(t, r)| *t == Token::Type && &line[r.clone()] == "'static")
        );
        assert_eq!(lexer.highlight_line("let a = 1;")[0].0, Token::Keyword);
        for literal in ["'é'", r"'\n'", r"'\x41'", r"'\u{1F600}'"] {
            assert_eq!(
                lexer.highlight_line(literal),
                [(Token::String, 0..literal.len())]
            );
        }
        for (lang, broken) in [
            ("rust", "\"abc"),
            ("yaml", "it's"),
            ("html", "don't"),
            ("diff", "it's"),
        ] {
            let mut lexer = LexState::new(lang);
            lexer.highlight_line(broken);
            assert_ne!(lexer.highlight_line("next")[0].0, Token::String);
        }
    }
    #[test]
    fn syntax_highlighter_preserves_exact_utf8_bytes_across_languages_and_multiline_comments() {
        for lang in [
            "rs", "ts", "py", "go", "cpp", "java", "kt", "swift", "sh", "json", "toml", "yaml",
            "sql", "html", "css", "patch",
        ] {
            let mut lexer = LexState::new(lang);
            for line in ["let 变量 = \"🪐\"; /* 开始", "still here */ foo(0x42);"] {
                let parts = lexer.highlight_line(line);
                assert_eq!(
                    parts
                        .iter()
                        .map(|(_, r)| &line[r.clone()])
                        .collect::<String>(),
                    line
                );
                if matches!(lang, "rs" | "ts") && line.starts_with("still") {
                    assert_eq!(parts[0], (Token::Comment, 0..13))
                }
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
