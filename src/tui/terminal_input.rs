use std::collections::VecDeque;
use std::io;
use std::time::{Duration, Instant};

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};

// Crossterm can emit a bare Escape when a Unix read ends at the first byte of
// a mouse report (crossterm-rs/crossterm#993). Resolve that ambiguity before
// Escape gets anywhere near the workbench, composer, or turn controls.
const ESCAPE_WAIT: Duration = Duration::from_millis(50);
const MAX_REPORT_TAIL: usize = "[<255;65535;65535M".len();

#[derive(Default)]
pub(super) struct TerminalInput {
    pending: VecDeque<Event>,
}

impl TerminalInput {
    pub(super) fn read_with(
        &mut self,
        timeout: Duration,
        mut read: impl FnMut(Duration) -> io::Result<Option<Event>>,
    ) -> io::Result<Option<Event>> {
        let event = match self.pending.pop_front() {
            Some(event) => Some(event),
            None => read(timeout)?,
        };
        let Some(event) = event else {
            return Ok(None);
        };
        if let Event::Key(key) = &event
            && key.code == KeyCode::Esc
            && key.kind == KeyEventKind::Press
            && key.modifiers.is_empty()
            && let Some(mouse) = self.recover_mouse_report(&mut read)?
        {
            return Ok(Some(Event::Mouse(mouse)));
        }
        Ok(Some(event))
    }

    fn recover_mouse_report(
        &mut self,
        read: &mut impl FnMut(Duration) -> io::Result<Option<Event>>,
    ) -> io::Result<Option<MouseEvent>> {
        let deadline = Instant::now() + ESCAPE_WAIT;
        let mut tail = String::with_capacity(MAX_REPORT_TAIL);
        while tail.len() < MAX_REPORT_TAIL {
            let Some(event) = read(deadline.saturating_duration_since(Instant::now()))? else {
                break;
            };
            let next = plain_char(&event);
            self.pending.push_back(event);
            let Some(ch) = next else { break };
            tail.push(ch);
            if tail.len() <= 2 {
                if !"[<".starts_with(&tail) {
                    break;
                }
            } else if matches!(ch, 'M' | 'm') {
                if let Some(mouse) = decode_mouse_report(&tail) {
                    self.pending.clear();
                    return Ok(Some(mouse));
                }
                break;
            } else if !ch.is_ascii_digit() && ch != ';' {
                break;
            }
        }
        Ok(None)
    }
}

fn plain_char(event: &Event) -> Option<char> {
    match event {
        Event::Key(KeyEvent {
            code: KeyCode::Char(ch),
            kind: KeyEventKind::Press,
            modifiers,
            ..
        }) if modifiers.is_empty() || *modifiers == KeyModifiers::SHIFT => Some(*ch),
        _ => None,
    }
}

fn decode_mouse_report(tail: &str) -> Option<MouseEvent> {
    let release = tail.ends_with('m');
    let fields = tail.strip_prefix("[<")?.strip_suffix(['M', 'm'])?;
    let mut fields = fields.split(';');
    let code: u8 = fields.next()?.parse().ok()?;
    let column = fields.next()?.parse::<u16>().ok()?.checked_sub(1)?;
    let row = fields.next()?.parse::<u16>().ok()?.checked_sub(1)?;
    if fields.next().is_some() {
        return None;
    }
    let mut modifiers = KeyModifiers::NONE;
    modifiers.set(KeyModifiers::SHIFT, code & 4 != 0);
    modifiers.set(KeyModifiers::ALT, code & 8 != 0);
    modifiers.set(KeyModifiers::CONTROL, code & 16 != 0);
    let kind = match code & !0b0001_1100 {
        0..=2 => {
            let button =
                [MouseButton::Left, MouseButton::Middle, MouseButton::Right][usize::from(code & 3)];
            if release {
                MouseEventKind::Up(button)
            } else {
                MouseEventKind::Down(button)
            }
        }
        3 => MouseEventKind::Up(MouseButton::Left),
        32..=34 => MouseEventKind::Drag(
            [MouseButton::Left, MouseButton::Middle, MouseButton::Right][usize::from(code & 3)],
        ),
        35 | 96 | 97 => MouseEventKind::Moved,
        64 => MouseEventKind::ScrollUp,
        65 => MouseEventKind::ScrollDown,
        66 => MouseEventKind::ScrollLeft,
        67 => MouseEventKind::ScrollRight,
        _ => return None,
    };
    Some(MouseEvent {
        kind,
        column,
        row,
        modifiers,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(text: &str) -> impl Iterator<Item = Event> + '_ {
        text.chars().map(|ch| Event::Key(KeyCode::Char(ch).into()))
    }

    #[test]
    fn split_mouse_report_is_delivered_as_a_single_wheel_event() {
        let mut input = TerminalInput::default();
        let mut events = [Event::Key(KeyCode::Esc.into())]
            .into_iter()
            .chain(keys("[<65;112;31Mx"));
        let mut read = |_| Ok(events.next());
        assert_eq!(
            input.read_with(Duration::ZERO, &mut read).unwrap(),
            Some(Event::Mouse(MouseEvent {
                kind: MouseEventKind::ScrollDown,
                column: 111,
                row: 30,
                modifiers: KeyModifiers::NONE,
            }))
        );
        assert_eq!(
            input.read_with(Duration::ZERO, read).unwrap(),
            keys("x").next()
        );
    }

    #[test]
    fn ordinary_escape_and_typed_or_pasted_text_keep_their_order() {
        let mut input = TerminalInput::default();
        let escape = Event::Key(KeyCode::Esc.into());
        let paste = Event::Paste("[<65;112;31M".into());
        let expected: Vec<_> = [escape.clone()]
            .into_iter()
            .chain(keys("[<literal"))
            .chain([paste.clone(), escape])
            .collect();
        let mut next = expected.iter().cloned();
        for event in &expected {
            assert_eq!(
                input
                    .read_with(Duration::ZERO, |_| Ok(next.next()))
                    .unwrap()
                    .as_ref(),
                Some(event)
            );
        }
    }
}
