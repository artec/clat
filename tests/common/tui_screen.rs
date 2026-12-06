//! Decode the cursor and erase sequences emitted by the CLAT renderer.
use unicode_width::UnicodeWidthChar;
use vte::{Params, Parser, Perform};

pub struct Screen {
    rows: Vec<Vec<char>>,
    width: usize,
    x: usize,
    y: usize,
}

impl Screen {
    pub fn read(bytes: &[u8], cols: u16, rows: u16) -> Self {
        let mut screen = Self::new(cols, rows);
        Parser::new().advance(&mut screen, bytes);
        screen
    }

    pub fn new(cols: u16, rows: u16) -> Self {
        let width = usize::from(cols);
        Self {
            rows: vec![vec![' '; width]; usize::from(rows)],
            width,
            x: 0,
            y: 0,
        }
    }

    pub fn row(&self, y: usize) -> String {
        self.rows[y].iter().copied().collect()
    }

    pub fn find(&self, text: &str) -> Option<(usize, usize)> {
        self.rows.iter().enumerate().find_map(|(y, row)| {
            let line: String = row.iter().copied().collect();
            let index = line.find(text)?;
            Some((line[..index].chars().count(), y))
        })
    }
}

impl Perform for Screen {
    fn print(&mut self, ch: char) {
        let width = ch.width().unwrap_or(0);
        if width == 0 {
            return;
        }
        if let Some(row) = self.rows.get_mut(self.y) {
            if let Some(cell) = row.get_mut(self.x) {
                *cell = ch;
            }
            if width == 2
                && let Some(cell) = row.get_mut(self.x + 1)
            {
                *cell = ' ';
            }
        }
        self.x = (self.x + width).min(self.width);
    }

    fn execute(&mut self, byte: u8) {
        if byte == b'\r' {
            self.x = 0;
        } else if byte == b'\n' {
            self.y += 1;
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], ignore: bool, action: char) {
        if ignore || !intermediates.is_empty() {
            return;
        }
        let mut params = params.iter().map(|part| usize::from(part[0]));
        let first = params.next().unwrap_or(0);
        let distance = first.max(1);
        match action {
            'H' | 'f' => {
                self.y = distance - 1;
                self.x = params.next().unwrap_or(1).max(1) - 1;
            }
            'J' if first == 2 => self.rows.iter_mut().for_each(|row| row.fill(' ')),
            'K' if first == 0 => {
                if let Some(tail) = self
                    .rows
                    .get_mut(self.y)
                    .and_then(|row| row.get_mut(self.x..))
                {
                    tail.fill(' ');
                }
            }
            'A' => self.y = self.y.saturating_sub(distance),
            'B' => self.y = self.y.saturating_add(distance),
            'C' => self.x = self.x.saturating_add(distance),
            'D' => self.x = self.x.saturating_sub(distance),
            'G' => self.x = distance - 1,
            _ => {}
        }
    }
}
