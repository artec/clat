use super::*;
use crate::dsh::{
    client::DshApiError,
    queue::{self, Delivery, Operation},
};

/// One unchanged composer draft may be retried after losing its transport receipt.
pub(super) struct PromptAttempt {
    id: uuid::Uuid,
    draft: u64,
    attachment_ids: Vec<uuid::Uuid>,
    delivery: Delivery,
}

pub(super) struct Pending {
    id: uuid::Uuid,
    affects_steering: bool,
}

impl DshState {
    pub(in crate::tui) fn holds_attachment_path(&self, path: &std::path::Path) -> bool {
        self.attachment_requests
            .values()
            .any(|snapshot| snapshot.contains_path(path))
    }
    fn settle_queue(
        &mut self,
        session: &str,
        generation: u64,
        request: uuid::Uuid,
        operation: &Operation,
        accepted: bool,
    ) -> (bool, Option<attachments::DshAttachmentSnapshot>) {
        let snapshot = self.attachment_requests.remove(&request);
        let owns_reply = self.connected
            && self.generation == generation
            && self.current_session() == Some(session)
            && self
                .queue_pending
                .as_ref()
                .is_some_and(|pending| pending.id == request);
        if owns_reply {
            self.queue_pending = None;
            if accepted
                && let Operation::Enqueue { prompt_id, .. } = operation
                && self
                    .prompt_attempts
                    .get(session)
                    .is_some_and(|attempt| attempt.id == *prompt_id)
            {
                self.prompt_attempts.remove(session);
            }
        }
        (owns_reply, snapshot)
    }
}

impl App {
    pub(in crate::tui) fn dsh_queue_available(&self) -> bool {
        self.dsh
            .as_ref()
            .is_some_and(|dsh| dsh.projections.get("inbox").is_some_and(Value::is_object))
    }

    pub(in crate::tui) fn dsh_queue_busy(&self) -> bool {
        self.dsh
            .as_ref()
            .is_some_and(|dsh| dsh.queue_pending.is_some() || !dsh.connected)
    }

    pub(in crate::tui) fn dsh_next_turn_items(&self) -> Vec<queue::Item> {
        queue::next_turn(
            self.dsh
                .as_ref()
                .and_then(|dsh| dsh.projections.get("inbox")),
        )
    }

    pub(in crate::tui) fn dsh_workbench_pending_inputs(&self) -> Vec<queue::Item> {
        self.dsh_next_turn_items()
            .into_iter()
            .chain(self.dsh_pending_steering())
            .collect()
    }

    fn dsh_pending_steering(&self) -> Vec<queue::Item> {
        let Some(dsh) = self.dsh.as_ref().filter(|dsh| dsh.connected) else {
            return Vec::new();
        };
        queue::pending_steering(dsh.projections.get("inbox"))
            .into_iter()
            .filter(|item| !dsh.admitted_inputs.contains_key(&item.id))
            .collect()
    }

    pub(in crate::tui) fn dsh_has_pending_steering(&self) -> bool {
        !self.dsh_pending_steering().is_empty()
    }

    pub(in crate::tui) fn sync_dsh_pending_steering(&mut self) {
        let Some(dsh) = self.dsh.as_mut() else {
            return;
        };
        if let Some(inbox_seq) = dsh.projections.seq_of("inbox") {
            dsh.admitted_inputs
                .retain(|_, admitted| *admitted > inbox_seq);
        }
        let items = self
            .dsh_pending_steering()
            .into_iter()
            .map(|item| {
                item.text()
                    .unwrap_or_else(|| self.locale.text("tui.dsh_steering_attachments").to_owned())
            })
            .collect();
        self.conversation.set_pending_steering(items);
    }

    pub(super) fn dsh_observe_admitted_input(&mut self, event: &SessionEvent) {
        if event.event_type != "user/message" || event.data["source"]["kind"] != "user" {
            return;
        }
        let Some(dsh) = self.dsh.as_mut() else {
            return;
        };
        let (Some(id), Ok(seq)) = (event.data["id"].as_str(), i64::try_from(event.seq)) else {
            return;
        };
        // The transcript and projection can advance in either order.
        if dsh
            .projections
            .seq_of("inbox")
            .is_none_or(|watermark| watermark < seq)
        {
            dsh.admitted_inputs
                .retain(|_, admitted| *admitted >= seq.saturating_sub(512));
            dsh.admitted_inputs.insert(id.to_owned(), seq);
            self.sync_dsh_pending_steering();
        }
    }

    pub(in crate::tui) fn recall_dsh_steering(&mut self) -> bool {
        let Some(dsh) = self.dsh.as_ref() else {
            return false;
        };
        let item = self.dsh_pending_steering().pop();
        let steering_in_flight = dsh
            .queue_pending
            .as_ref()
            .is_some_and(|pending| pending.affects_steering);
        if steering_in_flight || (item.is_some() && self.dsh_queue_busy()) {
            self.flash_message(UiMessage::new("tui.queue_waiting"));
            return true;
        }
        let Some(item) = item else {
            return false;
        };
        if let Some(text) = item.text() {
            self.send_dsh_queue(Operation::Remove {
                id: item.id,
                recall: Some(text),
            });
        } else {
            self.flash_message(UiMessage::new("tui.dsh_queue_attachment_recall"));
        }
        true
    }

    pub(in crate::tui) fn enqueue_dsh_next_turn(&mut self) {
        if !self.running {
            self.flash_message(UiMessage::new("tui.queue_hint"));
            return;
        }
        self.submit_dsh_composer(true);
    }

    pub(in crate::tui) fn submit_dsh_composer(&mut self, queued: bool) {
        self.submit_dsh_draft(if queued {
            Delivery::Queued
        } else {
            Delivery::Immediate
        });
    }

    pub(in crate::tui) fn steer_dsh_composer(&mut self) {
        if self.input.text().trim_start().starts_with('/') {
            self.flash_message(UiMessage::new(
                "tui.slash_commands_run_when_idle_steering_sends_plain_text",
            ));
            return;
        }
        self.submit_dsh_draft(Delivery::Steer);
    }

    fn submit_dsh_draft(&mut self, delivery: Delivery) {
        let text = self.input.expanded_text();
        let snapshot = self.attachments.dsh_snapshot();
        if text.trim().is_empty() && snapshot.is_empty() {
            return;
        }
        if !self.share_drafts.items(&self.session_id).is_empty() || self.clipboard_image_pending {
            self.flash_message(UiMessage::new("tui.queue_text_only_draft_kept"));
            return;
        }
        let draft = self.input.generation();
        let Some(dsh) = self.dsh.as_mut() else {
            return;
        };
        let Some(session) = dsh.current_session().map(str::to_owned) else {
            self.flash_message(UiMessage::new("tui.dsh_no_session"));
            return;
        };
        let attachment_ids = snapshot.identities();
        dsh.prompt_attempts.retain(|_, attempt| {
            attempt.draft == draft && attempt.attachment_ids == attachment_ids
        });
        let previous = dsh.prompt_attempts.get(&session);
        let retry = previous.is_some();
        let attempt = PromptAttempt {
            id: previous.map_or_else(uuid::Uuid::new_v4, |attempt| attempt.id),
            draft,
            attachment_ids,
            delivery: previous.map_or(delivery, |attempt| attempt.delivery),
        };
        let operation = Operation::Enqueue {
            prompt_id: attempt.id,
            retry,
            text,
            draft,
            attachments: snapshot.parts(),
            delivery: attempt.delivery,
        };
        let Some(request) = self.request_dsh_queue(operation) else {
            return;
        };
        if let Some(dsh) = self.dsh.as_mut() {
            dsh.prompt_attempts.insert(session, attempt);
            if !snapshot.is_empty() {
                dsh.attachment_requests.insert(request, snapshot);
            }
        }
    }

    pub(in crate::tui) fn promote_dsh_next_turn(&mut self) {
        if let Some(item) = self.dsh_next_turn_items().into_iter().next() {
            self.send_dsh_queue(Operation::Promote { id: item.id });
        }
    }

    pub(in crate::tui) fn select_dsh_pending_input(&mut self, id: &str, recall: bool) {
        let Some(item) = self
            .dsh_workbench_pending_inputs()
            .into_iter()
            .find(|item| item.id == id)
        else {
            self.flash_message(UiMessage::new("tui.queue_item_missing"));
            return;
        };
        let text = if recall {
            let Some(text) = item.text() else {
                self.flash_message(UiMessage::new("tui.dsh_queue_attachment_recall"));
                return;
            };
            Some(text)
        } else {
            None
        };
        self.send_dsh_queue(Operation::Remove {
            id: item.id,
            recall: text,
        });
    }

    pub(in crate::tui) fn send_dsh_queue(&mut self, operation: Operation) -> bool {
        self.request_dsh_queue(operation).is_some()
    }

    fn request_dsh_queue(&mut self, operation: Operation) -> Option<uuid::Uuid> {
        let idle_prompt = matches!(
            &operation,
            Operation::Enqueue {
                delivery: Delivery::Immediate,
                ..
            }
        );
        if (!idle_prompt && !self.dsh_queue_available())
            || self.dsh_queue_busy()
            || (self.running && self.cancel_requested)
        {
            self.flash_message(UiMessage::new("tui.queue_waiting"));
            return None;
        }
        let affects_steering = match &operation {
            Operation::Enqueue { delivery, .. } => *delivery == Delivery::Steer,
            Operation::Promote { .. } => true,
            Operation::Remove {
                id,
                recall: Some(_),
            } => self
                .dsh_pending_steering()
                .iter()
                .any(|item| item.id == *id),
            _ => false,
        };
        let dsh = self.dsh.as_mut()?;
        let Some(session) = dsh.current_session().map(str::to_owned) else {
            self.flash_message(UiMessage::new("tui.dsh_no_session"));
            return None;
        };
        let request = uuid::Uuid::new_v4();
        let task = DshTask::Queue {
            session,
            generation: dsh.generation,
            request,
            operation,
        };
        if dsh.tasks.send(task).is_err() {
            self.flash_message(UiMessage::new("tui.dsh_connecting"));
            return None;
        }
        dsh.queue_pending = Some(Pending {
            id: request,
            affects_steering,
        });
        Some(request)
    }

    pub(super) fn dsh_queue_finished(
        &mut self,
        session: &str,
        generation: u64,
        request: uuid::Uuid,
        operation: Operation,
        result: Result<(), DshApiError>,
    ) {
        let Some(dsh) = self.dsh.as_mut() else {
            return;
        };
        let (owns_reply, snapshot) =
            dsh.settle_queue(session, generation, request, &operation, result.is_ok());
        if let Some(snapshot) = snapshot {
            let removed = if owns_reply && result.is_ok() {
                self.attachments.remove_sent(&snapshot)
            } else {
                Vec::new()
            };
            self.release_core_staged_attachment_paths(removed);
        }
        if !owns_reply {
            return;
        }
        if let Err(error) = result {
            if let Operation::Edit { id, .. } = &operation {
                self.dsh_queue_edit_finished(id, false);
            }
            if error.code == "prompt-status-unknown" {
                self.flash_message(UiMessage::new("tui.dsh_prompt_status_unknown"));
                return;
            }
            self.flash_message(
                UiMessage::new("tui.message_queue_operation_failed_value")
                    .arg("error", error.to_string()),
            );
            return;
        }
        let message = match operation {
            Operation::Enqueue {
                text,
                draft,
                delivery,
                ..
            } => {
                if self.input.generation() == draft {
                    self.input.take();
                    self.input.remember(text);
                }
                match delivery {
                    Delivery::Queued => "tui.queue_added",
                    Delivery::Immediate => "tui.sending_progress",
                    Delivery::Steer => "tui.steering_progress",
                }
            }
            Operation::Promote { .. } => "tui.queue_promoted",
            Operation::Remove {
                recall: Some(text), ..
            } => {
                self.input.prepend_recalled_line(&text);
                "tui.queue_recalled"
            }
            Operation::Remove { recall: None, .. } => "tui.queue_removed",
            Operation::Edit { id, .. } => {
                self.dsh_queue_edit_finished(&id, true);
                "tui.dsh_queue_edited"
            }
        };
        self.flash_message(UiMessage::new(message));
    }
}
