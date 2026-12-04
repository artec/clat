//! 着色 Diff 渲染（TUI-OC-03）：为 `edit_file` 预览与 `F6 -> Git` 统一提供
//! 对齐行号槽与语义着色，保留控制字符显化（`^X`）与严格宽屏/窄屏折行。

mod highlight;
use super::{syntax::LexState, theme, wrap_text};
use clat_core::client_ports::presentation::LocaleContext;
use ratatui::text::{Line, Span};

/// 控制字符显化：`\t` 展成 4 空格，其他不可打印 ASCII 控制符显式标为 `^X` / `^?`，
/// 确保权限审阅与 Diff 预览不会隐藏终端逃逸或欺骗字符。
pub(crate) fn visible_text(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            '\t' => "    ".to_owned(),
            '\n' => ch.to_string(),
            '\x00'..='\x1f' => format!("^{}", (b'@' + ch as u8) as char),
            '\x7f' => "^?".to_owned(),
            _ => ch.to_string(),
        })
        .collect()
}

/// 渲染 `edit_file` 的旧/新代码对比：跨两段统一行号槽宽度并按增删角色着色。
pub(crate) fn render_edit_diff(
    path: &str,
    old: &str,
    new: &str,
    width: usize,
    locale: LocaleContext,
) -> Vec<Line<'static>> {
    let old_lines: Vec<String> = visible_text(old).split('\n').map(str::to_owned).collect();
    let new_lines: Vec<String> = visible_text(new).split('\n').map(str::to_owned).collect();
    let max_line = old_lines.len().max(new_lines.len()).max(1);
    let gutter = digit_width(max_line).max(2);
    let lang = extension(path);
    let mut old_marks = vec![Vec::new(); old_lines.len()];
    let mut new_marks = vec![Vec::new(); new_lines.len()];
    for (i, (a, b)) in old_lines.iter().zip(&new_lines).enumerate() {
        (old_marks[i], new_marks[i]) = highlight::changed(a, b, old_lines.len() != new_lines.len());
    }
    let mut out = Vec::new();
    out.push(Line::from(Span::styled(
        locale.text("tui.preview_old").to_owned(),
        theme::style(theme::Role::Dim),
    )));
    push_numbered_block(
        &mut out,
        &old_lines,
        &old_marks,
        lang,
        '-',
        theme::Role::DiffRemoved,
        gutter,
        width,
    );
    out.push(Line::from(Span::styled(
        locale.text("tui.preview_new").to_owned(),
        theme::style(theme::Role::Dim),
    )));
    push_numbered_block(
        &mut out,
        &new_lines,
        &new_marks,
        lang,
        '+',
        theme::Role::DiffAdded,
        gutter,
        width,
    );
    out
}

fn extension(path: &str) -> &str {
    std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
}
#[allow(clippy::too_many_arguments)]
fn push_numbered_block(
    out: &mut Vec<Line<'static>>,
    logical_lines: &[String],
    marks: &[Vec<std::ops::Range<usize>>],
    lang: &str,
    sign: char,
    role: theme::Role,
    gutter: usize,
    width: usize,
) {
    let body_width = width.saturating_sub(gutter + 4).max(1);
    let gutter_style = theme::style(theme::Role::DiffGutter);
    let body_style = theme::style(role);
    let mut lexer = LexState::new(lang);
    for (idx, logical) in logical_lines.iter().enumerate() {
        let first = out.len();
        let num = idx + 1;
        for (part, wrapped) in wrap_text(logical, body_width).into_iter().enumerate() {
            let gutter_text = if part == 0 {
                format!("{num:>gutter$} ")
            } else {
                format!("{:>gutter$} ", "")
            };
            let sign_text = if part == 0 {
                format!("{sign} ")
            } else {
                "  ".to_owned()
            };
            out.push(Line::from(vec![
                Span::styled(gutter_text, gutter_style),
                Span::styled(format!("{sign_text}{wrapped}"), body_style),
            ]));
        }
        highlight::decorate(&mut out[first..], logical, 2, &mut lexer, &marks[idx], sign);
    }
}

fn header_extension(raw: &str) -> Option<&str> {
    let path = raw
        .strip_prefix("+++ ")
        .or_else(|| raw.strip_prefix("--- "))?
        .split_whitespace()
        .next()?;
    Some(extension(path)).filter(|s| !s.is_empty())
}
/// 渲染 Git Unified Diff：自动识别标准 unified diff 与未跟踪新文件的全 `+` 补丁，
/// 统一旧/新双列行号槽宽度并按语义角色着色；其余普通文本回落为纯折行。
pub(crate) fn render_unified_diff(
    text: &str,
    width: usize,
    locale: LocaleContext,
    path: &str,
) -> Vec<Line<'static>> {
    let normalized = visible_text(text);
    if looks_like_unified_diff(&normalized) {
        let raw_lines: Vec<&str> = normalized.split('\n').collect();
        let content = hunk_content(&raw_lines);
        let max_line = scan_max_unified_line(&raw_lines, &content);
        let col_w = digit_width(max_line).max(2);
        let mut out = Vec::new();
        let mut old_no: Option<usize> = None;
        let mut new_no: Option<usize> = None;
        let changes = highlight::unified_changes(&raw_lines, &content);
        let mut old = LexState::new("");
        let mut new = LexState::new("");
        let mut lang = extension(path);
        for (i, raw) in raw_lines.iter().copied().enumerate() {
            if raw.starts_with("diff --git ") {
                old_no = None;
                new_no = None;
                lang = extension(raw.split_whitespace().last().unwrap_or(""));
            }
            if !content[i]
                && let Some(ext) = header_extension(raw)
            {
                lang = ext;
            }
            if let Some((start, _)) = parse_hunk_header(raw) {
                push_gap(&mut out, start, old_no, locale);
                old = LexState::new(lang);
                new = LexState::new(lang);
            }
            let numbered = content[i];
            let before = out.len();
            render_unified_line(
                &mut out,
                raw,
                &mut old_no,
                &mut new_no,
                col_w,
                width,
                numbered,
            );
            if numbered
                && let Some(sign) = raw.chars().next().filter(|c| matches!(c, '+' | '-' | ' '))
            {
                use crate::tui::syntax::SyntaxHighlighter;
                if sign == ' ' {
                    old.highlight_line(&raw[1..]);
                }
                highlight::decorate(
                    &mut out[before..],
                    &raw[1..],
                    1,
                    if sign == '-' { &mut old } else { &mut new },
                    &changes[i],
                    sign,
                );
            }
        }
        return out;
    }
    let trimmed_lines = strip_trailing_empty_line(&normalized);
    if is_untracked_added_patch(&trimmed_lines) {
        return render_untracked_added_patch(&trimmed_lines, width, extension(path));
    }
    wrap_text(&normalized, width.max(1))
        .into_iter()
        .map(Line::from)
        .collect()
}

fn push_gap(
    out: &mut Vec<Line<'static>>,
    start: usize,
    old_no: Option<usize>,
    locale: LocaleContext,
) {
    if let Some(gap) = old_no
        .and_then(|end| start.checked_sub(end))
        .filter(|gap| *gap > 0)
    {
        let msg = clat_core::client_ports::presentation::UiMessage::new("tui.diff_unchanged_lines")
            .arg("count", gap);
        out.push(Line::from(Span::styled(
            format!("  … {}", locale.render(&msg)),
            theme::style(theme::Role::Dim),
        )));
    }
}

fn strip_trailing_empty_line(text: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines.len() > 1 && lines.last() == Some(&"") {
        lines.pop();
    }
    lines
}

fn is_untracked_added_patch(lines: &[&str]) -> bool {
    !lines.is_empty() && lines.iter().all(|line| line.starts_with('+'))
}

fn render_untracked_added_patch(lines: &[&str], width: usize, lang: &str) -> Vec<Line<'static>> {
    let col_w = digit_width(lines.len()).max(2);
    let mut out = Vec::with_capacity(lines.len());
    let mut lexer = LexState::new(lang);
    for (idx, raw) in lines.iter().enumerate() {
        let start = out.len();
        let rest = raw.strip_prefix('+').unwrap_or(raw);
        push_dual_gutter_line(
            &mut out,
            None,
            Some(idx + 1),
            '+',
            rest,
            theme::Role::DiffAdded,
            col_w,
            width,
        );
        highlight::decorate(&mut out[start..], rest, 1, &mut lexer, &[], '+');
    }
    out
}

fn render_unified_line(
    out: &mut Vec<Line<'static>>,
    raw: &str,
    old_no: &mut Option<usize>,
    new_no: &mut Option<usize>,
    col_w: usize,
    width: usize,
    content: bool,
) {
    if let Some((old_start, new_start)) = parse_hunk_header(raw) {
        *old_no = Some(old_start);
        *new_no = Some(new_start);
        push_styled_wrapped(out, raw, theme::Role::DiffHunk, width);
        return;
    }
    if !content && is_file_header(raw) {
        let role = if raw.starts_with("diff --git ") {
            theme::Role::Bold
        } else {
            theme::Role::DiffGutter
        };
        push_styled_wrapped(out, raw, role, width);
        return;
    }
    if let Some(rest) = raw.strip_prefix('-')
        && let Some(old) = *old_no
    {
        *old_no = Some(old.saturating_add(1));
        push_dual_gutter_line(
            out,
            Some(old),
            None,
            '-',
            rest,
            theme::Role::DiffRemoved,
            col_w,
            width,
        );
    } else if let Some(rest) = raw.strip_prefix('+')
        && let Some(new) = *new_no
    {
        *new_no = Some(new.saturating_add(1));
        push_dual_gutter_line(
            out,
            None,
            Some(new),
            '+',
            rest,
            theme::Role::DiffAdded,
            col_w,
            width,
        );
    } else if let Some(rest) = raw.strip_prefix(' ')
        && let (Some(old), Some(new)) = (*old_no, *new_no)
    {
        *old_no = Some(old.saturating_add(1));
        *new_no = Some(new.saturating_add(1));
        push_dual_gutter_line(
            out,
            Some(old),
            Some(new),
            ' ',
            rest,
            theme::Role::DiffContext,
            col_w,
            width,
        );
    } else {
        push_styled_wrapped(out, raw, theme::Role::DiffGutter, width);
    }
}

fn looks_like_unified_diff(text: &str) -> bool {
    text.lines()
        .any(|line| line.starts_with("@@ ") || line.starts_with("diff --git "))
}

fn is_file_header(line: &str) -> bool {
    line.starts_with("diff --git ")
        || line.starts_with("index ")
        || line.starts_with("--- ")
        || line.starts_with("+++ ")
        || line.starts_with("new file mode ")
        || line.starts_with("deleted file mode ")
}

fn parse_hunk_header(line: &str) -> Option<(usize, usize)> {
    let body = line.strip_prefix("@@ -")?;
    let (old_part, rest) = body.split_once(" +")?;
    let (new_part, _) = rest.split_once(" @@")?;
    let old_start = old_part.split(',').next()?.parse::<usize>().ok()?;
    let new_start = new_part.split(',').next()?.parse::<usize>().ok()?;
    Some((old_start, new_start))
}

// Hunk lengths distinguish file metadata from source starting with "-- " or "++ ".
fn hunk_content(lines: &[&str]) -> Vec<bool> {
    let mut remaining = (0usize, 0usize);
    lines
        .iter()
        .map(|line| {
            if let Some(spec) = line
                .strip_prefix("@@ -")
                .and_then(|s| s.split_once(" @@"))
                .map(|v| v.0)
                && let Some((old, new)) = spec.split_once(" +")
            {
                let count = |r: &str| {
                    r.split_once(',')
                        .map_or(Some(1), |(_, n)| n.parse().ok())
                        .unwrap_or(0)
                };
                remaining = (count(old), count(new));
                return false;
            }
            match line.as_bytes().first() {
                Some(b'-') if remaining.0 > 0 => remaining.0 -= 1,
                Some(b'+') if remaining.1 > 0 => remaining.1 -= 1,
                Some(b' ') if remaining.0 > 0 && remaining.1 > 0 => {
                    remaining.0 -= 1;
                    remaining.1 -= 1
                }
                Some(b'\\') => return false,
                _ => {
                    remaining = (0, 0);
                    return false;
                }
            }
            true
        })
        .collect()
}

fn scan_max_unified_line(lines: &[&str], content: &[bool]) -> usize {
    let mut max_no = 1usize;
    let mut old_no = 0usize;
    let mut new_no = 0usize;
    for (line, numbered) in lines.iter().zip(content) {
        if let Some((o, n)) = parse_hunk_header(line) {
            old_no = o;
            new_no = n;
            max_no = max_no.max(old_no).max(new_no);
        } else if !numbered {
            continue;
        } else if line.starts_with('-') {
            max_no = max_no.max(old_no);
            old_no = old_no.saturating_add(1);
        } else if line.starts_with('+') {
            max_no = max_no.max(new_no);
            new_no = new_no.saturating_add(1);
        } else if line.starts_with(' ') {
            max_no = max_no.max(old_no).max(new_no);
            old_no = old_no.saturating_add(1);
            new_no = new_no.saturating_add(1);
        }
    }
    max_no
}

fn push_styled_wrapped(out: &mut Vec<Line<'static>>, text: &str, role: theme::Role, width: usize) {
    let style = theme::style(role);
    for wrapped in wrap_text(text, width.max(1)) {
        out.push(Line::from(Span::styled(wrapped, style)));
    }
}

#[allow(clippy::too_many_arguments)]
fn push_dual_gutter_line(
    out: &mut Vec<Line<'static>>,
    old: Option<usize>,
    new: Option<usize>,
    sign: char,
    body: &str,
    role: theme::Role,
    col_w: usize,
    width: usize,
) {
    let prefix_w = col_w * 2 + 4;
    let body_w = width.saturating_sub(prefix_w).max(1);
    let gutter_style = theme::style(theme::Role::DiffGutter);
    let body_style = theme::style(role);
    let fmt_opt = |n: Option<usize>| match n {
        Some(v) => format!("{v:>col_w$}"),
        None => format!("{:>col_w$}", ""),
    };
    for (part, wrapped) in wrap_text(body, body_w).into_iter().enumerate() {
        let gutter = if part == 0 {
            format!("{} {} ", fmt_opt(old), fmt_opt(new))
        } else {
            format!("{:>col_w$} {:>col_w$} ", "", "")
        };
        let marker = if part == 0 { sign } else { ' ' };
        out.push(Line::from(vec![
            Span::styled(gutter, gutter_style),
            Span::styled(format!("{marker}{wrapped}"), body_style),
        ]));
    }
}

fn digit_width(value: usize) -> usize {
    value.max(1).to_string().len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_markers_in_hunk_are_numbered_source_lines() {
        let patch = "--- a/file.rs\n+++ b/file.rs\n@@ -8,2 +8,2 @@\n--- old\n+++ new\n context";
        let rows = render_unified_diff(patch, 80, LocaleContext::default(), "");
        assert!(rows.iter().any(|row| row.to_string() == " 8    --- old"));
        assert!(rows.iter().any(|row| row.to_string() == "    8 +++ new"));
        assert!(rows.iter().any(|row| row.to_string() == " 9  9  context"));
    }

    #[test]
    fn diff_intraline_emphasis_marks_only_changed_tokens_without_dropping_text() {
        let old = "let x = foo(1);";
        let new = "let x = bar(1);";
        let patch = format!("diff --git a/a.rs b/a.rs\n@@ -1 +1 @@\n-{old}\n+{new}");
        let p = theme::current();
        for lines in [
            render_edit_diff("a.rs", old, new, 80, LocaleContext::default()),
            render_unified_diff(&patch, 80, LocaleContext::default(), ""),
        ] {
            for (body, word, bg, emphasis) in [
                (old, "foo", p.diff_delete_bg, p.diff_delete_emph),
                (new, "bar", p.diff_insert_bg, p.diff_insert_emph),
            ] {
                let row = lines
                    .iter()
                    .find(|row| row.to_string().ends_with(body))
                    .unwrap();
                let marked = row
                    .spans
                    .iter()
                    .filter(|s| s.style.bg == Some(emphasis))
                    .map(|s| s.content.as_ref())
                    .collect::<String>();
                assert_eq!(marked, word);
                assert!(
                    row.spans
                        .iter()
                        .filter(|s| s.content.contains("let") || s.content.contains("(1)"))
                        .all(|s| s.style.bg == Some(bg))
                );
            }
        }
    }

    #[test]
    fn diff_multi_hunk_renders_unchanged_line_gap_summary() {
        let patch = "@@ -1 +1 @@\n-old\n+new\n@@ -17 +17 @@\n next";
        let rows = render_unified_diff(patch, 80, LocaleContext::default(), "");
        let gap = rows
            .iter()
            .position(|r| r.to_string().contains("15 unchanged lines"))
            .unwrap();
        assert!(rows[gap - 1].to_string().ends_with("+new"));
        assert!(rows[gap + 1].to_string().starts_with("@@ -17"));
    }

    #[test]
    fn edit_diff_aligns_gutters_colors_added_and_removed_and_exposes_controls() {
        let old = (1..=10)
            .map(|i| format!("old line {i}\x07"))
            .collect::<Vec<_>>()
            .join("\n");
        let new = "new line 1\nnew line 2";
        let lines = render_edit_diff("file.rs", &old, new, 80, LocaleContext::default());

        let removed = lines
            .iter()
            .find(|line| line.to_string().contains("old line 1^G"))
            .expect("removed line with visible control char");
        assert!(
            removed.to_string().starts_with(" 1 - old line 1^G"),
            "aligned 2-digit gutter expected, got: {}",
            removed
        );
        assert_eq!(
            removed.spans[1].style,
            theme::style(theme::Role::DiffRemoved)
        );

        let added = lines
            .iter()
            .find(|line| line.to_string().contains("new line 1"))
            .expect("added line");
        assert!(
            added.to_string().starts_with(" 1 + new line 1"),
            "new block shares unified gutter width: {}",
            added
        );
        assert_eq!(added.spans[1].style, theme::style(theme::Role::DiffAdded));
    }

    #[test]
    fn unified_diff_computes_consistent_dual_gutters_across_hunks() {
        let patch = concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "--- a/src/a.rs\n",
            "+++ b/src/a.rs\n",
            "@@ -8,2 +8,2 @@\n",
            " ctx\n",
            "-old\n",
            "+new\n",
            "@@ -98,2 +98,3 @@\n",
            " keep\n",
            "+added1\n",
            "+added2\n",
        );
        let lines = render_unified_diff(patch, 80, LocaleContext::default(), "");
        // 第二个 hunk 达到三位数行号（100），首个 hunk 也应按 3 列对齐。
        let first_del = lines
            .iter()
            .find(|l| l.to_string().contains("-old"))
            .expect("removed line");
        assert!(
            first_del.to_string().starts_with("  9     -old"),
            "3-digit unified dual gutter expected, got: {:?}",
            first_del.to_string()
        );
        assert_eq!(
            first_del.spans[1].style,
            theme::style(theme::Role::DiffRemoved)
        );

        let last_add = lines
            .iter()
            .find(|l| l.to_string().contains("+added2"))
            .expect("second added line");
        assert!(
            last_add.to_string().starts_with("    100 +added2"),
            "line 100 expected in new gutter, got: {:?}",
            last_add.to_string()
        );
        assert_eq!(
            last_add.spans[1].style,
            theme::style(theme::Role::DiffAdded)
        );
    }

    #[test]
    fn non_diff_detail_falls_back_to_plain_wrapping() {
        let lines =
            render_unified_diff("commit abcdef\n\nFix bug", 40, LocaleContext::default(), "");
        assert_eq!(lines[0].to_string(), "commit abcdef");
        assert_eq!(lines[2].to_string(), "Fix bug");
    }

    #[test]
    fn untracked_plus_only_patch_renders_line_numbers_and_added_style() {
        let patch = "+fn alpha() {}\n+fn beta() {}\n++++literal pluses\n";
        let lines = render_unified_diff(patch, 80, LocaleContext::default(), "");
        assert_eq!(lines.len(), 3);
        assert!(lines[0].to_string().starts_with("    1 +fn alpha() {}"));
        assert!(lines[1].to_string().starts_with("    2 +fn beta() {}"));
        assert!(lines[2].to_string().starts_with("    3 ++++literal pluses"));
        for line in &lines {
            assert_eq!(line.spans[0].style, theme::style(theme::Role::DiffGutter));
            assert_eq!(line.spans[1].style, theme::style(theme::Role::DiffAdded));
        }
    }
}
