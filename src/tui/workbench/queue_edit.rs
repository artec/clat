use super::*;
use crate::dsh::queue::Operation;
use crossterm::event::KeyModifiers;

pub(super) struct Edit {
    id: String,
    original: String,
    buffer: InputBuffer,
    submitting: bool,
}

impl App {
    pub(super) fn open_dsh_queue_editor(&mut self) -> bool {
        if self.dsh.is_none() {
            return false;
        }
        let Some(view) = self
            .workbench
            .as_ref()
            .filter(|view| view.view == View::QueueDetail)
        else {
            return false;
        };
        let Some(selected) = view.queue.get(view.selection) else {
            return false;
        };
        let Some(text) = self
            .dsh_next_turn_items()
            .into_iter()
            .find(|item| item.id == selected.id)
            .and_then(|item| item.text())
        else {
            self.flash_message(UiMessage::new("tui.dsh_queue_attachment_recall"));
            return true;
        };
        let mut buffer = InputBuffer::new(Vec::new());
        buffer.insert_str(&text);
        let edit = Edit {
            id: selected.id.clone(),
            original: text,
            buffer,
            submitting: false,
        };
        self.workbench.as_mut().expect("queue workbench").queue_edit = Some(edit);
        true
    }

    pub(super) fn handle_dsh_queue_editor(&mut self, key: KeyEvent) -> bool {
        let Some(view) = self.workbench.as_mut() else {
            return false;
        };
        let Some(edit) = &mut view.queue_edit else {
            return false;
        };
        if edit.submitting {
            return true;
        }
        match key.code {
            KeyCode::Esc => view.queue_edit = None,
            KeyCode::Enter if key.modifiers.contains(KeyModifiers::SHIFT) => {
                edit.buffer.insert_newline()
            }
            KeyCode::Enter if !edit.buffer.text().trim().is_empty() => self.submit_dsh_queue_edit(),
            _ if super::super::keys::apply_buffer_edit_key(&mut edit.buffer, key) => {}
            KeyCode::Char(ch)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                edit.buffer.insert_char(ch)
            }
            _ => {}
        }
        true
    }

    fn submit_dsh_queue_edit(&mut self) {
        let Some(edit) = self
            .workbench
            .as_ref()
            .and_then(|view| view.queue_edit.as_ref())
        else {
            return;
        };
        let unchanged = self
            .dsh_next_turn_items()
            .into_iter()
            .any(|item| item.id == edit.id && item.text().as_deref() == Some(&edit.original));
        if !unchanged {
            self.flash_message(UiMessage::new("tui.dsh_queue_edit_conflict"));
            return;
        }
        let operation = Operation::Edit {
            id: edit.id.clone(),
            text: edit.buffer.expanded_text(),
        };
        if self.send_dsh_queue(operation)
            && let Some(edit) = self
                .workbench
                .as_mut()
                .and_then(|view| view.queue_edit.as_mut())
        {
            edit.submitting = true;
        }
    }

    pub(in crate::tui) fn dsh_queue_edit_finished(&mut self, id: &str, success: bool) {
        if let Some(view) = self.workbench.as_mut()
            && let Some(edit) = view.queue_edit.as_mut().filter(|edit| edit.id == id)
        {
            if success {
                view.queue_edit = None;
            } else {
                edit.submitting = false;
            }
        }
    }

    pub(super) fn queue_editor_lines(
        &self,
        edit: &Edit,
        width: usize,
        visible: usize,
    ) -> Vec<Line<'static>> {
        let text = edit.buffer.text();
        let (before, after) = text.split_at(edit.buffer.cursor());
        let rendered = format!("{before}▏{after}");
        let lines = super::wrap_text(&rendered, width.max(1));
        let cursor = lines
            .iter()
            .position(|line| line.contains('▏'))
            .unwrap_or(0);
        let room = visible.saturating_sub(1);
        let mut rows = lines
            .into_iter()
            .skip(cursor.saturating_add(1).saturating_sub(room))
            .take(room)
            .map(Line::from)
            .collect::<Vec<_>>();
        rows.push(Line::from(self.locale.text("tui.dsh_queue_edit_keys")));
        rows
    }
}
