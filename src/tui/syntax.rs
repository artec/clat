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
}
