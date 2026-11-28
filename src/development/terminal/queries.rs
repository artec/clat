//! Answers a program's terminal queries inside the Host.
//!
//! vi and other full-screen programs write a query and then wait briefly for
//! the terminal's answer. The page used to answer only after it had drawn the
//! query, so the bytes arrived after the program had restored the shell and
//! were typed onto the prompt. The Host answers from the bytes it just read.

use super::*;

const PARAMS: usize = 4;

#[derive(Clone, Copy)]
pub(super) struct QueryReport {
    row: u16,
    col: u16,
    alternate: bool,
    application_cursor: bool,
    application_keypad: bool,
    hide_cursor: bool,
    bracketed_paste: bool,
    mouse: vt100::MouseProtocolMode,
    encoding: vt100::MouseProtocolEncoding,
}

impl QueryReport {
    pub(super) fn from_screen(screen: &vt100::Screen) -> Self {
        let (row, col) = screen.cursor_position();
        Self {
            row,
            col,
            alternate: screen.alternate_screen(),
            application_cursor: screen.application_cursor(),
            application_keypad: screen.application_keypad(),
            hide_cursor: screen.hide_cursor(),
            bracketed_paste: screen.bracketed_paste(),
            mouse: screen.mouse_protocol_mode(),
            encoding: screen.mouse_protocol_encoding(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Ground,
    Esc,
    Csi,
    Osc,
    OscEsc,
}

#[derive(Clone, Copy)]
struct CsiBuild {
    prefix: u8,
    intermediate: u8,
    params: [u16; PARAMS],
    count: u8,
    current: u16,
    digits: bool,
    open: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OscPayload {
    Empty,
    Query,
    Other,
}

#[derive(Clone, Copy)]
struct OscBuild {
    id: i32,
    payload: OscPayload,
    body: bool,
}

pub(super) struct QueryScanner {
    phase: Phase,
    csi: CsiBuild,
    osc: OscBuild,
    foreground: [u8; 3],
    background: [u8; 3],
    cursor: [u8; 3],
    cursor_blink: bool,
}

impl Default for QueryScanner {
    fn default() -> Self {
        Self {
            phase: Phase::Ground,
            csi: CsiBuild::new(),
            osc: OscBuild::new(),
            foreground: [0xed, 0xed, 0xed],
            background: [0x17, 0x17, 0x17],
            cursor: [0xed, 0xed, 0xed],
            cursor_blink: false,
        }
    }
}

impl QueryScanner {
    pub(super) fn apply_theme(&mut self, value: &Value) {
        if let Some(color) = color_field(value, "foreground") {
            self.foreground = color;
        }
        if let Some(color) = color_field(value, "background") {
            self.background = color;
        }
        if let Some(color) = color_field(value, "cursor") {
            self.cursor = color;
        }
        if let Some(blink) = value.get("cursorBlink").and_then(|item| item.as_bool()) {
            self.cursor_blink = blink;
        }
    }

    pub(super) fn feed(&mut self, bytes: &[u8], report: &QueryReport) -> Vec<u8> {
        let mut replies = Vec::new();
        for &byte in bytes {
            self.byte(byte, report, &mut replies);
        }
        replies
    }

    fn byte(&mut self, byte: u8, report: &QueryReport, out: &mut Vec<u8>) {
        if byte == 0x18 || byte == 0x1a {
            self.phase = Phase::Ground;
            return;
        }
        match self.phase {
            Phase::Ground => self.ground(byte),
            Phase::Esc => self.escape(byte),
            Phase::Csi => self.csi(byte, report, out),
            Phase::Osc => self.osc(byte, out),
            Phase::OscEsc => self.osc_escape(byte, out),
        }
    }

    fn ground(&mut self, byte: u8) {
        if byte == 0x1b {
            self.phase = Phase::Esc;
        }
    }

    fn escape(&mut self, byte: u8) {
        match byte {
            b'[' => {
                self.csi = CsiBuild::new();
                self.phase = Phase::Csi;
            }
            b']' => {
                self.osc = OscBuild::new();
                self.phase = Phase::Osc;
            }
            0x1b => {}
            _ => self.phase = Phase::Ground,
        }
    }

    fn csi(&mut self, byte: u8, report: &QueryReport, out: &mut Vec<u8>) {
        if byte == 0x1b {
            self.phase = Phase::Esc;
            return;
        }
        if (0x3c..=0x3f).contains(&byte)
            && self.csi.count == 0
            && !self.csi.digits
            && self.csi.intermediate == 0
        {
            if self.csi.prefix == 0 {
                self.csi.prefix = byte;
            }
            return;
        }
        if byte.is_ascii_digit() {
            if self.csi.intermediate != 0 || !self.csi.push_digit(byte) {
                self.phase = Phase::Ground;
            }
            return;
        }
        if byte == b';' {
            self.csi.finish_param();
            self.csi.open = true;
            return;
        }
        if (0x20..=0x2f).contains(&byte) {
            if self.csi.open {
                self.csi.finish_param();
            }
            self.csi.intermediate = byte;
            return;
        }
        if (0x40..=0x7e).contains(&byte) {
            self.csi.finish_for_final();
            self.reply_csi(byte, report, out);
        }
        self.phase = Phase::Ground;
    }

    fn reply_csi(&self, final_byte: u8, report: &QueryReport, out: &mut Vec<u8>) {
        let param = self.csi.params[0];
        let single = self.csi.count == 1;
        let private = self.csi.prefix == b'?';
        match (
            self.csi.prefix,
            self.csi.intermediate,
            final_byte,
            single,
            param,
        ) {
            (0, 0, b'c', true, 0) => out.extend_from_slice(b"\x1b[?1;2c"),
            (b'>', 0, b'c', true, 0) => out.extend_from_slice(b"\x1b[>0;276;0c"),
            (0, 0, b'n', true, 5) => out.extend_from_slice(b"\x1b[0n"),
            (0, 0, b'n', true, 6) => push_cursor(out, false, report.row, report.col),
            (b'?', 0, b'n', true, 6) => push_cursor(out, true, report.row, report.col),
            (0 | b'?', b'$', b'p', true, _) => {
                push_mode(out, private, param, self.mode_value(param, report))
            }
            _ => {}
        }
    }

    fn mode_value(&self, mode: u16, report: &QueryReport) -> u8 {
        if self.csi.prefix != b'?' {
            return match mode {
                2 => 4,
                4 | 20 => 2,
                12 => 3,
                _ => 0,
            };
        }
        let on = |enabled| if enabled { 1 } else { 2 };
        match mode {
            1 => on(report.application_cursor),
            6 | 45 | 1004 | 1016 => 2,
            7 | 1048 => 1,
            8 => 3,
            9 => on(report.mouse == vt100::MouseProtocolMode::Press),
            12 => on(self.cursor_blink),
            25 => on(!report.hide_cursor),
            66 => on(report.application_keypad),
            67 | 1005 | 1015 => 4,
            1000 => on(report.mouse == vt100::MouseProtocolMode::PressRelease),
            1002 => on(report.mouse == vt100::MouseProtocolMode::ButtonMotion),
            1003 => on(report.mouse == vt100::MouseProtocolMode::AnyMotion),
            1006 => on(report.encoding == vt100::MouseProtocolEncoding::Sgr),
            47 | 1047 | 1049 => on(report.alternate),
            2004 => on(report.bracketed_paste),
            _ => 0,
        }
    }

    fn osc(&mut self, byte: u8, out: &mut Vec<u8>) {
        if byte == 0x1b {
            self.phase = Phase::OscEsc;
            return;
        }
        if byte == 0x07 {
            self.finish_osc(out);
            self.phase = Phase::Ground;
            return;
        }
        if !self.osc.body {
            if byte.is_ascii_digit() && self.osc.push_id(byte) {
                return;
            }
            if byte == b';' {
                self.osc.body = true;
                self.osc.payload = OscPayload::Empty;
                return;
            }
            self.phase = Phase::Ground;
            return;
        }
        self.osc.push_payload(byte);
    }

    fn osc_escape(&mut self, byte: u8, out: &mut Vec<u8>) {
        if byte == b'\\' {
            self.finish_osc(out);
            self.phase = Phase::Ground;
            return;
        }
        self.phase = if byte == 0x1b {
            Phase::Esc
        } else {
            Phase::Ground
        };
    }

    fn finish_osc(&self, out: &mut Vec<u8>) {
        if !self.osc.body || self.osc.payload != OscPayload::Query {
            return;
        }
        let color = match self.osc.id {
            10 => self.foreground,
            11 => self.background,
            12 => self.cursor,
            _ => return,
        };
        push_color(out, self.osc.id as u16, color);
    }
}

impl CsiBuild {
    fn new() -> Self {
        Self {
            prefix: 0,
            intermediate: 0,
            params: [0; PARAMS],
            count: 0,
            current: 0,
            digits: false,
            open: true,
        }
    }

    fn push_digit(&mut self, byte: u8) -> bool {
        let Some(next) = self
            .current
            .checked_mul(10)
            .and_then(|value| value.checked_add((byte - b'0') as u16))
        else {
            return false;
        };
        self.current = next;
        self.digits = true;
        true
    }

    fn finish_param(&mut self) {
        if self.count < PARAMS as u8 {
            self.params[self.count as usize] = self.current;
            self.count += 1;
        }
        self.current = 0;
        self.digits = false;
        self.open = false;
    }

    fn finish_for_final(&mut self) {
        if self.open {
            self.finish_param();
        }
    }
}

impl OscBuild {
    fn new() -> Self {
        Self {
            id: -1,
            payload: OscPayload::Empty,
            body: false,
        }
    }

    fn push_id(&mut self, byte: u8) -> bool {
        let digit = (byte - b'0') as i32;
        let next = if self.id < 0 {
            digit
        } else {
            self.id * 10 + digit
        };
        if next > 65535 {
            return false;
        }
        self.id = next;
        true
    }

    fn push_payload(&mut self, byte: u8) {
        self.payload = match (self.payload, byte) {
            (OscPayload::Empty, b'?') => OscPayload::Query,
            _ => OscPayload::Other,
        };
    }
}

fn push_u16(out: &mut Vec<u8>, value: u16) {
    let mut buf = [0u8; 5];
    let mut index = 5;
    let mut rest = value;
    loop {
        index -= 1;
        buf[index] = b'0' + (rest % 10) as u8;
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    out.extend_from_slice(&buf[index..]);
}

fn push_cursor(out: &mut Vec<u8>, private: bool, row: u16, col: u16) {
    out.extend_from_slice(b"\x1b[");
    if private {
        out.push(b'?');
    }
    push_u16(out, row.saturating_add(1));
    out.push(b';');
    push_u16(out, col.saturating_add(1));
    out.push(b'R');
}

fn push_mode(out: &mut Vec<u8>, private: bool, mode: u16, value: u8) {
    out.extend_from_slice(b"\x1b[");
    if private {
        out.push(b'?');
    }
    push_u16(out, mode);
    out.push(b';');
    out.push(b'0' + value);
    out.extend_from_slice(b"$y");
}

fn push_color(out: &mut Vec<u8>, id: u16, color: [u8; 3]) {
    out.extend_from_slice(b"\x1b]");
    push_u16(out, id);
    out.extend_from_slice(b";rgb:");
    for (index, channel) in color.iter().enumerate() {
        if index > 0 {
            out.push(b'/');
        }
        let hex = b"0123456789abcdef";
        out.push(hex[(channel >> 4) as usize]);
        out.push(hex[(channel & 0x0f) as usize]);
        out.push(hex[(channel >> 4) as usize]);
        out.push(hex[(channel & 0x0f) as usize]);
    }
    out.extend_from_slice(b"\x1b\\");
}

fn color_field(value: &Value, key: &str) -> Option<[u8; 3]> {
    let text = value.get(key)?.as_str()?.strip_prefix('#')?;
    if text.len() != 6 {
        return None;
    }
    Some([
        u8::from_str_radix(&text[0..2], 16).ok()?,
        u8::from_str_radix(&text[2..4], 16).ok()?,
        u8::from_str_radix(&text[4..6], 16).ok()?,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report() -> QueryReport {
        QueryReport::from_screen(vt100::Parser::new(24, 80, 0).screen())
    }

    #[test]
    fn device_queries_are_answered_from_the_output_bytes() {
        let mut scanner = QueryScanner::default();
        let screen = report();
        assert_eq!(scanner.feed(b"\x1b[>c", &screen), b"\x1b[>0;276;0c");
        assert!(scanner.feed(b"\x1b[>", &screen).is_empty());
        assert_eq!(scanner.feed(b"c", &screen), b"\x1b[>0;276;0c");
        assert_eq!(scanner.feed(b"\x1b[c", &screen), b"\x1b[?1;2c");
        assert_eq!(scanner.feed(b"\x1b[6n", &screen), b"\x1b[1;1R");
        assert_eq!(scanner.feed(b"\x1b[?12$p", &screen), b"\x1b[?12;2$y");
        assert_eq!(
            scanner.feed(b"\x1b]11;?\x1b\\", &screen),
            b"\x1b]11;rgb:1717/1717/1717\x1b\\"
        );
        assert_eq!(
            scanner.feed(b"\x1b]10;?\x07", &screen),
            b"\x1b]10;rgb:eded/eded/eded\x1b\\"
        );
        assert!(
            scanner
                .feed(b"vi README.md\r\n0;276;0c", &screen)
                .is_empty()
        );
        assert!(scanner.feed(b"\x1b[>0;276;0c", &screen).is_empty());
        assert!(scanner.feed(b"\x1b[?1;2c", &screen).is_empty());
        assert!(
            scanner
                .feed(b"\x1b]11;rgb:1717/1717/1717\x1b\\", &screen)
                .is_empty()
        );
        scanner.apply_theme(&json!({"background":"#242424","cursorBlink":true}));
        assert_eq!(
            scanner.feed(b"\x1b]11;?\x1b\\", &screen),
            b"\x1b]11;rgb:2424/2424/2424\x1b\\"
        );
        assert_eq!(scanner.feed(b"\x1b[?12$p", &screen), b"\x1b[?12;1$y");
    }
}
