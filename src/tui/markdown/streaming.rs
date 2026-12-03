//! 流式 Markdown 防跳变预处理（TUI-OC-10，纯逻辑、零外部依赖）。
//!
//! 仅作用于尚未落定的流式助手输出：
//! 1. 暂扣尾行尚未成型的块起手符（`#`/`-`/`>`/围栏/任务项/Alert 头等）；
//! 2. 对活跃末行未闭合的行内链接、图片、代码段与强调标记做临时自愈或隐藏；
//!
//! 落定后由调用方切回原 `render_markdown`，原文与落定态语义保持逐字节不变。

use std::borrow::Cow;

use super::{is_closing_fence, parse_opening_fence};

/// 对流式 Markdown 文本执行防跳变预处理；无需改动时零拷贝借用原串。
pub(super) fn stabilize_streaming_markdown(text: &str) -> Cow<'_, str> {
    if text.is_empty() || text.ends_with('\n') || text.ends_with('\r') {
        return Cow::Borrowed(text);
    }
    let normalized = if text.contains("\r\n") {
        Cow::Owned(text.replace("\r\n", "\n"))
    } else {
        Cow::Borrowed(text)
    };
    let (prefix, last_line) = match normalized.rfind('\n') {
        Some(idx) => (&normalized[..=idx], &normalized[idx + 1..]),
        None => ("", normalized.as_ref()),
    };

    if let Some((fence_ch, fence_len)) = open_fence_in(prefix) {
        let trimmed = last_line.trim();
        let partial_close = !trimmed.is_empty()
            && trimmed.len() < fence_len
            && trimmed.chars().all(|ch| ch == fence_ch);
        if partial_close {
            return Cow::Owned(prefix.strip_suffix('\n').unwrap_or(prefix).to_owned());
        }
        return Cow::Borrowed(text);
    }

    if is_pending_block_prefix(last_line) {
        return Cow::Owned(prefix.strip_suffix('\n').unwrap_or(prefix).to_owned());
    }

    let (line_prefix, body) = split_line_prefix(last_line);
    match heal_inline_body(body) {
        Cow::Borrowed(_) => Cow::Borrowed(text),
        Cow::Owned(healed) => {
            let mut out = String::with_capacity(prefix.len() + line_prefix.len() + healed.len());
            out.push_str(prefix);
            out.push_str(line_prefix);
            out.push_str(&healed);
            Cow::Owned(out)
        }
    }
}

/// 扫描已完成的前导行，判断末尾是否正处在未闭合的代码围栏内部。
fn open_fence_in(prefix: &str) -> Option<(char, usize)> {
    let mut fence: Option<(char, usize)> = None;
    for raw in prefix.lines() {
        if let Some((ch, len)) = fence {
            if is_closing_fence(raw, ch, len) {
                fence = None;
            }
        } else if let Some((ch, len, _)) = parse_opening_fence(raw) {
            fence = Some((ch, len));
        }
    }
    fence
}

/// 判断未换行的尾行是否为尚未成型的块起手符（暂扣可避免裸符号闪现再跳变）。
fn is_pending_block_prefix(last_line: &str) -> bool {
    let trimmed = last_line.trim();
    if trimmed.is_empty() || trimmed.len() > 16 {
        return false;
    }
    let bytes = trimmed.as_bytes();
    if bytes.iter().all(|&b| b == b'#') && bytes.len() <= 6 {
        return true;
    }
    if (bytes.iter().all(|&b| b == b'`') || bytes.iter().all(|&b| b == b'~')) && bytes.len() <= 3 {
        return true;
    }
    if (bytes.iter().all(|&b| b == b'-')
        || bytes.iter().all(|&b| b == b'*')
        || bytes.iter().all(|&b| b == b'_'))
        && bytes.len() <= 3
    {
        return true;
    }
    if matches!(trimmed, "+" | "•" | ">") {
        return true;
    }
    if matches!(
        trimmed,
        "- [" | "- [ " | "- [x" | "- [X" | "* [" | "* [ " | "* [x" | "* [X"
    ) {
        return true;
    }
    if trimmed.starts_with("> [!") && !trimmed.contains(']') {
        return true;
    }
    if let Some(num) = trimmed
        .strip_suffix('.')
        .or_else(|| trimmed.strip_suffix(')'))
        && !num.is_empty()
        && num.len() <= 6
        && num.bytes().all(|b| b.is_ascii_digit())
    {
        return true;
    }
    false
}

/// 剥离已成型的单行块前缀（标题、引用、列表、任务项），只对正文做行内自愈。
fn split_line_prefix(line: &str) -> (&str, &str) {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && bytes[i] == b' ' {
        i += 1;
    }
    // 跳过一级或多级引用前缀 `> `。
    while i < bytes.len() && bytes[i] == b'>' {
        i += 1;
        if i < bytes.len() && bytes[i] == b' ' {
            i += 1;
        }
    }
    let rest = &line[i..];
    // 标题：`#{1..6} `
    let hashes = rest.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) && rest.as_bytes().get(hashes) == Some(&b' ') {
        let split = i + hashes + 1;
        return (&line[..split], &line[split..]);
    }
    // 无序列表与任务列表：`- ` / `* ` / `+ ` / `- [ ] ` / `- [x] `
    for marker in ["- [ ] ", "- [x] ", "- [X] ", "* [ ] ", "* [x] ", "* [X] "] {
        if rest.starts_with(marker) {
            let split = i + marker.len();
            return (&line[..split], &line[split..]);
        }
    }
    if rest.starts_with("- ") || rest.starts_with("* ") || rest.starts_with("+ ") {
        let split = i + 2;
        return (&line[..split], &line[split..]);
    }
    // 有序列表：`1. `
    let digits = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if (1..=6).contains(&digits) && rest[digits..].starts_with(". ") {
        let split = i + digits + 2;
        return (&line[..split], &line[split..]);
    }
    (&line[..i], &line[i..])
}

/// 对活跃末行正文依次执行未闭合链接/图片收敛与反引号/强调栈自愈。
fn heal_inline_body(body: &str) -> Cow<'_, str> {
    let link_healed = heal_unclosed_link_tail(body);
    match heal_inline_delimiters(link_healed.as_ref()) {
        Cow::Borrowed(_) => link_healed,
        Cow::Owned(healed) => Cow::Owned(healed),
    }
}

/// 收敛尾部未闭合的 `[label](url...` 与 `![alt](url...`：
/// 链接暂显 `label` 隐藏半截 URL，图片暂隐为空。
fn heal_unclosed_link_tail(text: &str) -> Cow<'_, str> {
    let bytes = text.as_bytes();
    let Some(open_paren) = text.rfind("](") else {
        return Cow::Borrowed(text);
    };
    if text[open_paren + 2..].contains(')') || inside_unclosed_code_span(&text[..open_paren]) {
        return Cow::Borrowed(text);
    }
    let Some(open_bracket) = text[..open_paren].rfind('[') else {
        return Cow::Borrowed(text);
    };
    if open_bracket > 0 && bytes[open_bracket - 1] == b'\\' {
        return Cow::Borrowed(text);
    }
    let is_image = open_bracket > 0 && bytes[open_bracket - 1] == b'!';
    let cut_start = if is_image {
        open_bracket - 1
    } else {
        open_bracket
    };
    let label = &text[open_bracket + 1..open_paren];
    let mut out = String::with_capacity(cut_start + label.len());
    out.push_str(&text[..cut_start]);
    if !is_image {
        out.push_str(label);
    }
    Cow::Owned(out)
}

fn inside_unclosed_code_span(prefix: &str) -> bool {
    let mut open: Option<usize> = None;
    let bytes = prefix.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if open.is_none() && bytes[i] == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if bytes[i] == b'`' {
            let mut n = 0usize;
            while i + n < bytes.len() && bytes[i + n] == b'`' {
                n += 1;
            }
            match open {
                Some(len) if len == n => open = None,
                None => open = Some(n),
                _ => {}
            }
            i += n;
            continue;
        }
        i += 1;
    }
    open.is_some()
}

#[derive(Clone, Copy)]
struct OpenDelim {
    start: usize,
    ch: char,
    len: usize,
}

/// 扫描行内代码与强调标记（`***`/`**`/`__`/`~~`/`*`/`_`），对未闭合项补齐或剥离悬挂起手符。
fn heal_inline_delimiters(text: &str) -> Cow<'_, str> {
    let (code_open, stack) = scan_open_delimiters(text);
    if code_open.is_none() && stack.is_empty() {
        return Cow::Borrowed(text);
    }
    let mut base_end = text.len();
    let mut code_close = String::new();
    if let Some((start, len)) = code_open {
        let after = &text[start + len..];
        if after.trim().is_empty() {
            base_end = text[..start].trim_end_matches([' ', '\t']).len();
        } else {
            for _ in 0..len {
                code_close.push('`');
            }
        }
    }
    let mut cut = base_end;
    let mut emphasis_close = String::new();
    for delim in stack.into_iter().rev() {
        if delim.start >= cut {
            continue;
        }
        let after = &text[delim.start + delim.len..cut];
        if code_close.is_empty() && emphasis_close.is_empty() && after.trim().is_empty() {
            cut = text[..delim.start].trim_end_matches([' ', '\t']).len();
        } else {
            for _ in 0..delim.len {
                emphasis_close.push(delim.ch);
            }
        }
    }
    let base = if code_close.is_empty() && !emphasis_close.is_empty() {
        text[..cut].trim_end_matches([' ', '\t'])
    } else {
        &text[..cut]
    };
    let mut out = String::with_capacity(base.len() + code_close.len() + emphasis_close.len());
    out.push_str(base);
    out.push_str(&code_close);
    out.push_str(&emphasis_close);
    Cow::Owned(out)
}

fn scan_open_delimiters(text: &str) -> (Option<(usize, usize)>, Vec<OpenDelim>) {
    let mut code_open: Option<(usize, usize)> = None;
    let mut stack: Vec<OpenDelim> = Vec::new();
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut idx = 0usize;

    while idx < chars.len() {
        let (byte_pos, ch) = chars[idx];
        if code_open.is_none() && ch == '\\' {
            idx = (idx + 2).min(chars.len());
            continue;
        }
        if ch == '`' {
            let mut n = 0usize;
            while idx + n < chars.len() && chars[idx + n].1 == '`' {
                n += 1;
            }
            match code_open {
                Some((_, open_len)) if open_len == n => code_open = None,
                None => code_open = Some((byte_pos, n)),
                _ => {}
            }
            idx += n;
            continue;
        }
        if code_open.is_some() {
            idx += 1;
            continue;
        }
        if matches!(ch, '*' | '_' | '~') {
            let mut n = 0usize;
            while idx + n < chars.len() && chars[idx + n].1 == ch {
                n += 1;
            }
            let prev = idx.checked_sub(1).map(|p| chars[p].1);
            let next = chars.get(idx + n).map(|&(_, c)| c);
            apply_emphasis_run(&mut stack, byte_pos, ch, n, prev, next);
            idx += n;
            continue;
        }
        idx += 1;
    }
    (code_open, stack)
}

fn apply_emphasis_run(
    stack: &mut Vec<OpenDelim>,
    start: usize,
    ch: char,
    run: usize,
    prev: Option<char>,
    next: Option<char>,
) {
    if ch == '~' {
        if run == 2 {
            if let Some(pos) = stack.iter().rposition(|d| d.ch == '~' && d.len == 2) {
                stack.truncate(pos);
            } else if next.is_none_or(|c| !c.is_whitespace()) {
                stack.push(OpenDelim { start, ch, len: 2 });
            }
        }
        return;
    }
    let word_boundary = |c: Option<char>| c.is_some_and(|x| x.is_alphanumeric());
    let can_open = match ch {
        '_' => !word_boundary(prev) && next.is_none_or(|c| !c.is_whitespace()),
        '*' => next.is_none_or(|c| !c.is_whitespace()),
        _ => false,
    };
    let can_close = match ch {
        '_' => !word_boundary(next) && prev.is_some_and(|c| !c.is_whitespace()),
        '*' => prev.is_some_and(|c| !c.is_whitespace()),
        _ => false,
    };
    let mut rem = run.min(3);
    if can_close {
        while rem > 0 {
            if let Some(pos) = stack.iter().rposition(|d| d.ch == ch && d.len <= rem) {
                rem -= stack[pos].len;
                stack.truncate(pos);
            } else {
                break;
            }
        }
    }
    if rem > 0 && can_open {
        if rem == 3 {
            stack.push(OpenDelim { start, ch, len: 2 });
            stack.push(OpenDelim {
                start: start + 2,
                ch,
                len: 1,
            });
        } else {
            stack.push(OpenDelim {
                start,
                ch,
                len: rem,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::stabilize_streaming_markdown;

    #[test]
    fn heals_nested_emphasis_wrapping_unclosed_inline_code() {
        assert_eq!(
            stabilize_streaming_markdown("**bold `code"),
            "**bold `code`**"
        );
        assert_eq!(stabilize_streaming_markdown("**`code"), "**`code`**");
        assert_eq!(stabilize_streaming_markdown("**bold `"), "**bold**");
        assert_eq!(stabilize_streaming_markdown("**`"), "");
    }
}
