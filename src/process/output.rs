//! Bounded output ownership: offsets, loss reporting and JSON-safe text budgets.
use std::collections::VecDeque;

pub(crate) struct ByteRing {
    bytes: VecDeque<u8>,
    start: u64,
    end: u64,
    capacity: usize,
}

impl ByteRing {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            bytes: VecDeque::with_capacity(capacity),
            start: 0,
            end: 0,
            capacity,
        }
    }

    pub(crate) fn append(&mut self, chunk: &[u8]) {
        for byte in chunk {
            self.bytes.push_back(*byte);
            self.end = self.end.saturating_add(1);
            if self.bytes.len() > self.capacity {
                self.bytes.pop_front();
                self.start = self.start.saturating_add(1);
            }
        }
    }

    pub(crate) fn read_from(&self, cursor: u64, max_bytes: usize) -> (Vec<u8>, u64, bool, bool) {
        let lossy = cursor < self.start;
        let effective = cursor.max(self.start).min(self.end);
        let offset = usize::try_from(effective.saturating_sub(self.start)).unwrap_or(usize::MAX);
        let available = self.bytes.len().saturating_sub(offset);
        let take = available.min(max_bytes);
        let bytes = self
            .bytes
            .iter()
            .skip(offset)
            .take(take)
            .copied()
            .collect::<Vec<_>>();
        let next = effective.saturating_add(take as u64);
        (bytes, next, lossy, next < self.end)
    }

    pub(crate) fn available_from(&self, cursor: u64) -> usize {
        let effective = cursor.max(self.start).min(self.end);
        usize::try_from(self.end.saturating_sub(effective)).unwrap_or(usize::MAX)
    }

    /// A retained preceding newline proves a line boundary; lost bytes cannot.
    pub(crate) fn starts_line_at(&self, cursor: u64) -> bool {
        if cursor == 0 && self.start == 0 {
            return true;
        }
        let effective = cursor.max(self.start).min(self.end);
        let Some(index) = effective
            .checked_sub(self.start)
            .and_then(|offset| offset.checked_sub(1))
        else {
            return false;
        };
        usize::try_from(index)
            .ok()
            .and_then(|index| self.bytes.get(index))
            == Some(&b'\n')
    }

    pub(crate) fn snapshot(&self) -> Vec<u8> {
        self.bytes.iter().copied().collect()
    }

    pub(crate) fn end_offset(&self) -> u64 {
        self.end
    }
}

/// 将子进程输出字节按平台规则解码为合法 UTF-8，并返回是否发生有损替换。
/// 1. 优先严格 UTF-8 解码（零额外开销）；
/// 2. Windows 上当 UTF-8 失败时，按控制台输出代码页 -> 系统 ANSI -> OEM 代码页
///    依次严格尝试 `MultiByteToWideChar(..., MB_ERR_INVALID_CHARS, ...)`，把中文 GBK/CP936
///    等系统输出无损转为 UTF-8；损坏字节或无法识别的二进制仍安全退回 `from_utf8_lossy` 并标 `lossy = true`。
pub(crate) fn decode_platform_bytes(bytes: &[u8]) -> (String, bool) {
    decode_bytes_with_fallback(bytes, decode_native_codepage)
}

fn decode_bytes_with_fallback<F>(bytes: &[u8], fallback: F) -> (String, bool)
where
    F: FnOnce(&[u8]) -> Option<String>,
{
    if let Ok(text) = std::str::from_utf8(bytes) {
        return (text.to_owned(), false);
    }
    if let Some(decoded) = fallback(bytes) {
        return (decoded, false);
    }
    (String::from_utf8_lossy(bytes).into_owned(), true)
}

#[cfg(windows)]
fn decode_native_codepage(bytes: &[u8]) -> Option<String> {
    use windows_sys::Win32::Globalization::{GetACP, GetOEMCP};
    use windows_sys::Win32::System::Console::GetConsoleOutputCP;

    if bytes.is_empty() || bytes.len() > i32::MAX as usize {
        return None;
    }
    let mut candidates = [0u32; 3];
    let mut count = 0usize;
    for cp in unsafe { [GetConsoleOutputCP(), GetACP(), GetOEMCP()] } {
        // 0 表示无有效代码页，65001 是已失败过的 UTF-8。
        if cp == 0 || cp == 65001 || candidates[..count].contains(&cp) {
            continue;
        }
        candidates[count] = cp;
        count += 1;
    }
    for &cp in &candidates[..count] {
        if let Some(decoded) = multi_byte_to_string(cp, bytes) {
            return Some(decoded);
        }
    }
    None
}

#[cfg(windows)]
fn multi_byte_to_string(codepage: u32, bytes: &[u8]) -> Option<String> {
    use windows_sys::Win32::Globalization::{MB_ERR_INVALID_CHARS, MultiByteToWideChar};

    let input_len = i32::try_from(bytes.len()).ok()?;
    let needed = unsafe {
        MultiByteToWideChar(
            codepage,
            MB_ERR_INVALID_CHARS,
            bytes.as_ptr(),
            input_len,
            std::ptr::null_mut(),
            0,
        )
    };
    if needed <= 0 {
        return None;
    }
    let mut wide = vec![0u16; needed as usize];
    let written = unsafe {
        MultiByteToWideChar(
            codepage,
            MB_ERR_INVALID_CHARS,
            bytes.as_ptr(),
            input_len,
            wide.as_mut_ptr(),
            needed,
        )
    };
    if written <= 0 {
        return None;
    }
    wide.truncate(written as usize);
    String::from_utf16(&wide).ok()
}

#[cfg(not(windows))]
fn decode_native_codepage(_bytes: &[u8]) -> Option<String> {
    None
}

pub(crate) fn decode_output(bytes: &[u8], max_encoded_bytes: usize) -> (String, bool, bool) {
    let (mut text, lossy) = decode_platform_bytes(bytes);
    // The stream budget is also a model-facing JSON-string budget. Control
    // characters and replacement glyphs can expand during JSON encoding, so
    // a raw-byte cap alone is not enough to bound the actual tool result.
    let mut encoded = 0usize;
    let mut end = 0usize;
    for ch in text.chars() {
        let next = encoded.saturating_add(json_encoded_char_bytes(ch));
        if next > max_encoded_bytes {
            break;
        }
        encoded = next;
        end += ch.len_utf8();
    }
    let truncated = end < text.len();
    text.truncate(end);
    (text, lossy, truncated)
}

fn json_encoded_char_bytes(ch: char) -> usize {
    match ch {
        '"' | '\\' | '\u{0008}' | '\u{000c}' | '\n' | '\r' | '\t' => 2,
        '\u{0000}'..='\u{001f}' => 6,
        _ => ch.len_utf8(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_utf8_skips_codepage_fallback_and_stays_lossless() {
        let mut called = false;
        let (text, lossy) = decode_bytes_with_fallback("火花家教.exe".as_bytes(), |_| {
            called = true;
            Some("wrong".into())
        });
        assert!(!called, "valid UTF-8 must never invoke codepage fallback");
        assert!(!lossy);
        assert_eq!(text, "火花家教.exe");
    }

    #[test]
    fn non_utf8_uses_codepage_fallback_when_strict_decode_succeeds_and_marks_lossy_on_corrupt_bytes()
     {
        // GBK 编码的 "拒绝访问"（0xBE 0xDC 0xBE 0xF8 0xB7 0xC3 0xCE 0xCA）不是合法 UTF-8。
        let gbk: &[u8] = &[0xBE, 0xDC, 0xBE, 0xF8, 0xB7, 0xC3, 0xCE, 0xCA];
        let (without_fallback, fallback_miss_lossy) = decode_bytes_with_fallback(gbk, |_| None);
        assert!(fallback_miss_lossy);
        assert!(without_fallback.contains('\u{FFFD}'));
        let (decoded, lossy) =
            decode_bytes_with_fallback(gbk, |raw| (raw == gbk).then(|| "拒绝访问".to_owned()));
        assert!(!lossy);
        assert_eq!(decoded, "拒绝访问");

        // 损坏的二进制字节在回退严格拒绝后必须保持 lossy=true。
        let (corrupt, corrupt_lossy) = decode_bytes_with_fallback(&[0xFF, 0xFE], |_| None);
        assert!(corrupt_lossy);
        assert!(corrupt.contains('\u{FFFD}'));
    }
}
