//! 自管绘制收尾：单元格没变且光标没动时，不发会打断闪烁的光标转义。
use std::cell::{Cell, RefCell};
use std::io::{self, Write};

use crossterm::cursor::{Hide, MoveTo, Show};
use ratatui::Frame;
use ratatui::buffer::Buffer;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct CursorState {
    pub visible: bool,
    pub column: u16,
    pub row: u16,
}

thread_local! {
    static LAST_BUFFER: RefCell<Option<Buffer>> = const { RefCell::new(None) };
    static LAST_CURSOR: Cell<Option<CursorState>> = const { Cell::new(None) };
    static NEXT_CURSOR: Cell<Option<(u16, u16)>> = const { Cell::new(None) };
}

pub(super) fn sync_updates_enabled() -> bool {
    std::env::var_os("TMUX").is_none()
}

pub(super) fn reset_cursor() {
    NEXT_CURSOR.set(None);
}

pub(super) fn note_cursor(column: u16, row: u16) {
    NEXT_CURSOR.set(Some((column, row)));
}

pub(super) fn cursor_commands(
    previous: Option<CursorState>,
    next: CursorState,
    cells_changed: bool,
) -> Vec<u8> {
    if !cells_changed && previous == Some(next) {
        return Vec::new();
    }
    let mut out = Vec::new();
    if !next.visible {
        if cells_changed || previous.is_none_or(|state| state.visible) {
            push_command(&mut out, Hide);
        }
        return out;
    }
    if cells_changed || previous.is_none_or(|state| !state.visible) {
        push_command(&mut out, Show);
    }
    if cells_changed
        || previous.is_none_or(|state| state.column != next.column || state.row != next.row)
    {
        push_command(&mut out, MoveTo(next.column, next.row));
    }
    out
}

fn push_command(out: &mut Vec<u8>, command: impl crossterm::Command) {
    let mut text = String::new();
    let _ = command.write_ansi(&mut text);
    out.extend(text.into_bytes());
}

pub(super) fn render_frame(
    terminal: &mut ratatui::DefaultTerminal,
    draw: impl FnOnce(&mut Frame),
) -> io::Result<()> {
    terminal.autoresize()?;
    let mut frame = terminal.get_frame();
    draw(&mut frame);
    Ok(())
}

pub(super) fn finish_frame(terminal: &mut ratatui::DefaultTerminal) -> io::Result<()> {
    let area = terminal.current_buffer_mut().area;
    let resized = LAST_BUFFER.with_borrow(|slot| slot.as_ref().is_none_or(|b| b.area != area));
    let changed = remember_changed(terminal.current_buffer_mut());
    if changed {
        terminal.flush()?;
    }
    let term = std::env::var("TERM").unwrap_or_default();
    let tty = std::io::IsTerminal::is_terminal(&std::io::stdout());
    let overlay = super::osc8::drain_overlay(
        terminal.current_buffer_mut(),
        resized,
        super::osc8::link_output_allowed(tty, &term),
    )?;
    let cursor = take_cursor_bytes(changed || !overlay.is_empty());
    let tail = overlay_before_cursor(overlay, cursor);
    if !tail.is_empty() {
        std::io::stdout().write_all(&tail)?;
    }
    terminal.swap_buffers();
    terminal.backend_mut().flush()
}

fn overlay_before_cursor(overlay: Vec<u8>, cursor: Vec<u8>) -> Vec<u8> {
    let mut out = overlay;
    out.extend(cursor);
    out
}

fn take_cursor_bytes(changed: bool) -> Vec<u8> {
    let next = current_cursor();
    let previous = LAST_CURSOR.get();
    let bytes = cursor_commands(previous, next, changed);
    LAST_CURSOR.set(Some(next));
    bytes
}

fn remember_changed(current: &Buffer) -> bool {
    LAST_BUFFER.with(|slot| {
        let mut slot = slot.borrow_mut();
        let changed = slot.as_ref().is_none_or(|previous| {
            previous.area != current.area || previous.diff_iter(current).next().is_some()
        });
        if changed {
            *slot = Some(current.clone());
        }
        changed
    })
}

fn current_cursor() -> CursorState {
    match NEXT_CURSOR.get() {
        Some((column, row)) => CursorState {
            visible: true,
            column,
            row,
        },
        None => CursorState {
            visible: false,
            column: 0,
            row: 0,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parity_review_resize_invalidates_previous_frame() {
        let buffer = |w, h| Buffer::empty(ratatui::layout::Rect::new(0, 0, w, h));
        assert!(remember_changed(&buffer(80, 24)));
        assert!(remember_changed(&buffer(81, 24)));
        assert!(remember_changed(&buffer(81, 25)));
        assert!(!remember_changed(&buffer(81, 25)));
    }

    #[test]
    fn cursor_guard_suppresses_redundant_escapes_when_frame_unchanged() {
        let cursor = CursorState {
            visible: true,
            column: 4,
            row: 9,
        };
        let quiet = cursor_commands(Some(cursor), cursor, false);
        assert!(quiet.is_empty(), "{quiet:?}");
        let redrawn = cursor_commands(Some(cursor), cursor, true);
        assert!(!redrawn.is_empty());
        let moved = cursor_commands(
            Some(cursor),
            CursorState {
                column: 5,
                ..cursor
            },
            false,
        );
        assert!(!moved.is_empty());
        let cursor = cursor_commands(None, cursor, true);
        let overlay = b"\x1b]8;;https://order.example\x1b\\docs\x1b]8;;\x1b\\".to_vec();
        let tail = overlay_before_cursor(overlay.clone(), cursor.clone());
        assert!(tail.starts_with(&overlay));
        assert!(tail.ends_with(&cursor));
        assert!(overlay_before_cursor(Vec::new(), Vec::new()).is_empty());
        let hidden = CursorState {
            visible: false,
            column: 0,
            row: 0,
        };
        assert!(cursor_commands(Some(hidden), hidden, false).is_empty());
    }
}
