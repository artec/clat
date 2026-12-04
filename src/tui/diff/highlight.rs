use super::*;
use crate::tui::syntax::SyntectHighlighter;
use ratatui::style::Modifier;
use std::ops::Range;

fn words(s: &str) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut previous = None;
    for (i, c) in s.char_indices() {
        let class = if c.is_whitespace() {
            0
        } else if c.is_alphanumeric() || c == '_' {
            1
        } else {
            2
        };
        if previous == Some(class) && class != 2 {
            out.last_mut().unwrap().end = i + c.len_utf8()
        } else {
            out.push(i..i + c.len_utf8())
        }
        previous = Some(class);
    }
    out
}

/// Work is bounded before `similar` builds the word diff. Ranges refer to the input bytes.
pub(super) fn changed(
    a: &str,
    b: &str,
    require_similarity: bool,
) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    if a == b || a.len() > 512 || b.len() > 512 {
        return Default::default();
    }
    let left = words(a);
    let right = words(b);
    let left_words: Vec<&str> = left.iter().map(|range| &a[range.clone()]).collect();
    let right_words: Vec<&str> = right.iter().map(|range| &b[range.clone()]).collect();
    let diff = similar::TextDiff::configure()
        .timeout(std::time::Duration::from_millis(200))
        .diff_slices(&left_words, &right_words);
    let mut removed = Vec::new();
    let mut added = Vec::new();
    let mut equal = 0usize;
    for change in diff.iter_all_changes() {
        match change.tag() {
            similar::ChangeTag::Equal => equal += 1,
            similar::ChangeTag::Delete => {
                if let Some(index) = change.old_index() {
                    removed.push(left[index].clone());
                }
            }
            similar::ChangeTag::Insert => {
                if let Some(index) = change.new_index() {
                    added.push(right[index].clone());
                }
            }
        }
    }
    if require_similarity && equal * 5 < left.len().max(right.len()) * 2 {
        return Default::default();
    }
    (removed, added)
}
pub(super) fn decorate(
    lines: &mut [Line<'static>],
    body: &str,
    prefix: usize,
    lex: &mut SyntectHighlighter,
    changed: &[Range<usize>],
    sign: char,
) {
    let syntax = lex.ranges(body);
    let mut pos = 0;
    let mut tokens = syntax.iter().peekable();
    let mut diff = changed.iter().peekable();
    let p = theme::current();
    let line_colors = theme::level() == theme::ColorLevel::Basic
        || p.is_bandless()
        || p.diff_insert_emph == p.diff_insert_bg
        || p.diff_delete_emph == p.diff_delete_bg;
    for line in lines {
        if line.spans.len() != 2 {
            return;
        }
        let span = line.spans.pop().unwrap();
        let (marker, rest) = span.content.split_at(prefix);
        let base = span.style;
        line.spans.push(Span::styled(marker.to_owned(), base));
        for c in rest.chars() {
            while tokens.peek().is_some_and(|(_, r)| r.end <= pos) {
                tokens.next();
            }
            while diff.peek().is_some_and(|r| r.end <= pos) {
                diff.next();
            }
            let token = tokens
                .peek()
                .map_or_else(ratatui::style::Style::default, |(t, _)| *t);
            let mut style = base;
            if !line_colors || sign == ' ' {
                style = style.patch(token)
            }
            if diff.peek().is_some_and(|r| r.contains(&pos)) {
                style = if line_colors {
                    style.add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
                } else {
                    style.bg(if sign == '-' {
                        p.diff_delete_emph
                    } else {
                        p.diff_insert_emph
                    })
                };
            }
            // Keep the sign independent of token styles and copied code.
            if line.spans.len() > 2
                && let Some(last) = line.spans.last_mut()
                && last.style == style
            {
                last.content.to_mut().push(c)
            } else {
                line.spans.push(Span::styled(c.to_string(), style))
            }
            pos += c.len_utf8();
        }
    }
}
pub(super) fn unified_changes(lines: &[&str], content: &[bool]) -> Vec<Vec<Range<usize>>> {
    let mut result = vec![vec![]; lines.len()];
    let mut i = 0;
    while i < lines.len() {
        if !content[i] || !lines[i].starts_with('-') {
            i += 1;
            continue;
        }
        let start = i;
        while i < lines.len() && content[i] && lines[i].starts_with('-') {
            i += 1
        }
        let middle = i;
        while i < lines.len() && content[i] && lines[i].starts_with('+') {
            i += 1
        }
        for n in 0..(middle - start).min(i - middle) {
            let (a, b) = changed(
                &lines[start + n][1..],
                &lines[middle + n][1..],
                middle - start != i - middle,
            );
            result[start + n] = a;
            result[middle + n] = b;
        }
    }
    result
}
