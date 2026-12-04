//! `run_command` 输出里的 SGR 与回车进度行。颜色经主题入口还原。
use ratatui::text::{Line, Span};
use vte::{Params, Perform};

struct Piece {
    text: String,
    bold: bool,
    fg: Option<u8>,
}

struct Collector {
    done: Vec<Vec<Piece>>,
    line: Vec<Piece>,
    ended_nl: bool,
    carriage_return: bool,
    bold: bool,
    fg: Option<u8>,
}

impl Collector {
    fn new() -> Self {
        Self {
            done: Vec::new(),
            line: Vec::new(),
            ended_nl: false,
            carriage_return: false,
            bold: false,
            fg: None,
        }
    }

    fn push_char(&mut self, glyph: char) {
        if self.carriage_return {
            self.line.clear();
            self.carriage_return = false;
        }
        self.ended_nl = false;
        if let Some(last) = self.line.last_mut()
            && last.bold == self.bold
            && last.fg == self.fg
        {
            last.text.push(glyph);
            return;
        }
        self.line.push(Piece {
            text: glyph.to_string(),
            bold: self.bold,
            fg: self.fg,
        });
    }

    fn newline(&mut self) {
        self.done.push(std::mem::take(&mut self.line));
        self.ended_nl = true;
        self.carriage_return = false;
    }

    fn apply_sgr(&mut self, params: &Params) {
        let codes: Vec<u16> = if params.is_empty() {
            vec![0]
        } else {
            params
                .iter()
                .map(|part| part.first().copied().unwrap_or(0))
                .collect()
        };
        for code in codes {
            match code {
                0 => {
                    self.bold = false;
                    self.fg = None;
                }
                1 => self.bold = true,
                22 => self.bold = false,
                39 => self.fg = None,
                30..=37 | 90..=97 => self.fg = Some(code as u8),
                _ => {}
            }
        }
    }

    fn into_text(self) -> String {
        let mut parts: Vec<String> = self.done.iter().map(|pieces| join_pieces(pieces)).collect();
        if !self.line.is_empty() {
            parts.push(join_pieces(&self.line));
        }
        let mut text = parts.join("\n");
        if self.ended_nl {
            text.push('\n');
        }
        text
    }

    fn into_lines(self) -> Vec<Line<'static>> {
        let mut rows = self.done;
        if !self.line.is_empty() {
            rows.push(self.line);
        }
        rows.into_iter().map(styled_line).collect()
    }
}

fn join_pieces(pieces: &[Piece]) -> String {
    pieces.iter().map(|piece| piece.text.as_str()).collect()
}

fn styled_line(pieces: Vec<Piece>) -> Line<'static> {
    if pieces.is_empty() {
        return Line::from("");
    }
    Line::from(
        pieces
            .into_iter()
            .map(|piece| {
                Span::styled(
                    piece.text,
                    crate::tui::theme::ansi_sgr(piece.bold, piece.fg),
                )
            })
            .collect::<Vec<_>>(),
    )
}

impl Perform for Collector {
    fn print(&mut self, glyph: char) {
        self.push_char(glyph);
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\n' => self.newline(),
            b'\r' => self.carriage_return = true,
            _ => {}
        }
    }

    fn csi_dispatch(
        &mut self,
        params: &Params,
        _intermediates: &[u8],
        _ignore: bool,
        action: char,
    ) {
        if action == 'm' {
            self.apply_sgr(params);
        }
    }
}

fn collect(input: &str) -> Collector {
    let mut parser = vte::Parser::new();
    let mut collector = Collector::new();
    parser.advance(&mut collector, input.as_bytes());
    collector
}

pub(in crate::tui) fn plain_ansi(input: &str) -> String {
    collect(input).into_text()
}

pub(in crate::tui) fn ansi_lines(input: &str) -> Vec<Line<'static>> {
    if input.is_empty() {
        return Vec::new();
    }
    collect(input).into_lines()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_output_preserves_crlf_and_replaces_progress_line() {
        assert_eq!(
            plain_ansi("first\r\n10%\r100%\r\nlast\r"),
            "first\n100%\nlast"
        );
        assert_eq!(plain_ansi("a\n"), "a\n");
    }

    #[test]
    fn command_output_keeps_sgr_color_without_leaking_controls() {
        let raw = "\u{1b}[31mred\u{1b}[0m";
        assert_eq!(plain_ansi(raw), "red");
        let lines = ansi_lines(raw);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].spans[0].content.as_ref(), "red");
        assert_eq!(
            lines[0].spans[0].style.fg,
            crate::tui::theme::ansi_sgr(false, Some(31)).fg
        );
        let bold = ansi_lines("\u{1b}[1;32mgo\u{1b}[0m");
        assert_eq!(
            bold[0].spans[0].style,
            crate::tui::theme::ansi_sgr(true, Some(32))
        );
    }
}
