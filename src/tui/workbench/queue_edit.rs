use super::*;
use crate::dsh::queue::{Item, Operation};
use crossterm::event::KeyModifiers;

#[derive(Clone)]
pub(in crate::tui) struct HostQueueRequest {
    pub(in crate::tui) owner: Option<SessionId>,
    pub(in crate::tui) id: String,
    pub(in crate::tui) action: &'static str,
    pub(in crate::tui) params: serde_json::Value,
}

pub(super) struct Edit {
    original: Original,
    buffer: InputBuffer,
    submitting: bool,
}

enum Original {
    Dsh(Item),
    Host(clat_core::client_ports::input::PendingInputView),
}

impl Original {
    fn id(&self) -> &str {
        match self {
            Self::Dsh(item) => &item.id,
            Self::Host(item) => &item.id,
        }
    }
}

impl App {
    pub(super) fn open_dsh_queue_editor(&mut self) -> bool {
        let Some(view) = self
            .workbench
            .as_ref()
            .filter(|view| view.view == View::QueueDetail)
        else {
            return false;
        };
        let Some(row) = view.queue.get(view.selection) else {
            return false;
        };
        let item = match row {
            queue_rows::Row::Dsh(item) => item,
            queue_rows::Row::Pending(item) => return self.open_host_queue_editor(item.clone()),
        };
        let Some(text) = item.text() else {
            self.flash_message(UiMessage::new("tui.dsh_queue_attachment_recall"));
            return true;
        };
        let mut buffer = InputBuffer::new(Vec::new());
        buffer.insert_str(&text);
        let edit = Edit {
            original: Original::Dsh(item.clone()),
            buffer,
            submitting: false,
        };
        self.workbench.as_mut().expect("queue workbench").queue_edit = Some(edit);
        true
    }

    pub(in crate::tui) fn open_host_queue_editor(
        &mut self,
        item: clat_core::client_ports::input::PendingInputView,
    ) -> bool {
        let Some(view) = self.workbench.as_mut().filter(|_| item.phase == "queued") else {
            return false;
        };
        let mut buffer = InputBuffer::new(Vec::new());
        buffer.insert_str(&item.text);
        view.queue_edit = Some(Edit {
            original: Original::Host(item),
            buffer,
            submitting: false,
        });
        true
    }

    pub(in crate::tui) fn recall_local_queue_item(
        &mut self,
        item: &clat_core::client_ports::input::PendingInputView,
    ) {
        if self.native.is_none() {
            let Some(app) = &self.application else { return };
            let result = app.recall_terminal_input(&item.id, item.version, |paths| {
                if paths.is_empty() {
                    return Ok(());
                }
                self.attachments
                    .add_paths(self.project.root(), paths.to_vec())
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            });
            match result {
                Ok(view) => self.input.prepend_recalled_line(&view.text),
                Err(error) => self.flash_message(error.presentation()),
            }
            self.refresh_dsh_workbench_queue();
            return;
        }
        if item.draft.draft_scope_id.is_some()
            || !item.draft.session_shares.is_empty()
            || !item.draft.references.is_empty()
        {
            self.flash_message(UiMessage::new("tui.host_queue_recall_attachments"));
        } else {
            self.change_pending_queue_item(item, "recall", None);
        }
    }

    pub(in crate::tui) fn change_pending_queue_item(
        &mut self,
        item: &clat_core::client_ports::input::PendingInputView,
        action: &'static str,
        text: Option<String>,
    ) -> bool {
        if self.native.is_none() {
            return self.apply_terminal_queue_action(item, action, text);
        }
        if action == "recall"
            && let Some(request) = self.pending_recall_retry()
        {
            if request.id != item.id {
                self.flash_message(UiMessage::new("tui.queue_retry_pending"));
                return false;
            }
            return self.send_pending_queue_request(request);
        }
        let Some(native) = &self.native else {
            return false;
        };
        if !native.online || native.queue_pending || item.phase != "queued" {
            return false;
        }
        let selection = native.selection;
        let id = item.id.clone();
        let mut params = serde_json::json!({
            "id": id, "version": item.version,
            "operationId": uuid::Uuid::new_v4().to_string(),
            "expected_selection_generation": selection,
        });
        if action == "recall" {
            params["draftScopeId"] = serde_json::json!(uuid::Uuid::new_v4().to_string());
        }
        if action == "interject" {
            params["expectedTurn"] = serde_json::json!(
                native
                    .pending_turn_target
                    .as_deref()
                    .unwrap_or("unavailable")
            );
        }
        if let Some(text) = text {
            params["text"] = serde_json::json!(text);
        }
        self.send_pending_queue_request(HostQueueRequest {
            owner: self.session_id.clone(),
            id,
            action,
            params,
        })
    }

    pub(in crate::tui) fn pending_recall_retry(&self) -> Option<HostQueueRequest> {
        self.native
            .as_ref()?
            .pending_recall
            .get(&self.session_id)
            .cloned()
    }

    pub(in crate::tui) fn retry_pending_recall(&mut self) -> bool {
        self.pending_recall_retry()
            .is_some_and(|request| self.send_pending_queue_request(request))
    }

    fn send_pending_queue_request(&mut self, request: HostQueueRequest) -> bool {
        let (Some(native), Some(ui)) = (&mut self.native, self.event_sender.clone()) else {
            return false;
        };
        if !native.online || native.queue_pending {
            return false;
        }
        let (client, epoch, selection) = (native.client.clone(), native.epoch, native.selection);
        native.queue_pending = true;
        if request.action == "recall" {
            native
                .pending_recall
                .insert(request.owner.clone(), request.clone());
        }
        thread::spawn(move || {
            let method = format!("input.{}", request.action);
            let result = client.call_with_receipt(&method, &request.params);
            let _ = ui.send(UiEvent::Native(native::NativeEvent::HostQueueAction(
                epoch, selection, request, result,
            )));
        });
        true
    }

    fn apply_terminal_queue_action(
        &mut self,
        item: &clat_core::client_ports::input::PendingInputView,
        action: &str,
        text: Option<String>,
    ) -> bool {
        use clat_core::client_ports::input::PendingInputEdit;
        let Some(app) = &self.application else {
            return false;
        };
        let result = match action {
            "interject" => app.promote_terminal_input(&item.id, item.version),
            "delete" => app.delete_pending_input(&item.id, item.version).map(|_| ()),
            "update" => app.update_pending_input(
                &item.id,
                item.version,
                PendingInputEdit {
                    text: text.unwrap_or_default(),
                    keep_uploads: None,
                    attachments: Vec::new(),
                    draft_scope_id: None,
                },
                0,
                0,
            ),
            _ => return false,
        };
        if let Err(error) = result {
            self.flash_message(error.presentation());
        } else {
            self.dsh_queue_edit_finished(&item.id, true);
        }
        self.refresh_dsh_workbench_queue();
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
        let Original::Dsh(original) = &edit.original else {
            if let Original::Host(item) = &edit.original {
                let (item, text) = (item.clone(), edit.buffer.expanded_text());
                if self.change_pending_queue_item(&item, "update", Some(text))
                    && self.native.is_some()
                    && let Some(edit) = self
                        .workbench
                        .as_mut()
                        .and_then(|view| view.queue_edit.as_mut())
                {
                    edit.submitting = true;
                }
            }
            return;
        };
        let unchanged = self
            .dsh_workbench_pending_inputs()
            .iter()
            .any(|item| item == original);
        if !unchanged {
            self.flash_message(UiMessage::new("tui.dsh_queue_edit_conflict"));
            return;
        }
        let operation = Operation::Edit {
            id: original.id.clone(),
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
            && let Some(edit) = view
                .queue_edit
                .as_mut()
                .filter(|edit| edit.original.id() == id)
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
