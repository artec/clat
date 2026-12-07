//! Queue controls for the process-local Application or its attached Host.
use super::*;
use clat_core::client_ports::input::{InputPlacement, PendingInputView, PendingInputsView};
use crossterm::event::{KeyCode, KeyEvent};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RunningEnter {
    Legacy,
    Enqueue,
    Promote,
    Waiting,
    Offline,
    HoldAttachments,
    Empty,
}

impl App {
    pub(super) fn local_pending_queue(&self) -> PendingInputsView {
        if let Some(native) = &self.native {
            return native.host_pending_inputs.clone().unwrap_or_default();
        }
        self.application
            .as_ref()
            .map(|app| app.pending_inputs())
            .unwrap_or_default()
    }

    fn has_pending_queue_item(&self, placement: Option<InputPlacement>) -> bool {
        if let Some(native) = &self.native {
            return native.host_pending_inputs.as_ref().is_some_and(|pending| {
                pending.items.iter().any(|item| {
                    item.phase == "queued" && placement.is_none_or(|p| p == item.placement)
                })
            });
        }
        self.application
            .as_ref()
            .is_some_and(|app| app.has_pending_input(placement))
    }

    pub(super) fn running_enter(&self) -> RunningEnter {
        if self.running && self.dsh.is_some() {
            return self.dsh_running_enter();
        }
        let text = self.input.text();
        if !self.running || self.dsh_connect.is_some() || text.trim_start().starts_with('/') {
            return RunningEnter::Legacy;
        }
        if self.native.as_ref().is_some_and(|native| !native.online) {
            return RunningEnter::Offline;
        }
        if self.cancel_requested
            || self
                .native
                .as_ref()
                .is_some_and(|native| native.queue_pending || native.cancel_inflight.is_some())
        {
            return RunningEnter::Waiting;
        }
        if self.clipboard_image_pending
            || (self.native.is_none() && !self.share_drafts.items(&self.session_id).is_empty())
        {
            return RunningEnter::HoldAttachments;
        }
        if !text.trim().is_empty()
            || !self.attachments.is_empty()
            || !self.share_drafts.items(&self.session_id).is_empty()
        {
            return RunningEnter::Enqueue;
        }
        if text.is_empty() && self.has_pending_queue_item(Some(InputPlacement::NextTurn)) {
            RunningEnter::Promote
        } else {
            RunningEnter::Empty
        }
    }

    fn dsh_running_enter(&self) -> RunningEnter {
        let input = self.input.text().trim();
        if input.starts_with('/') || input.starts_with("@ ") {
            return RunningEnter::Legacy;
        }
        if self.cancel_requested || self.dsh_queue_busy() || !self.dsh_queue_available() {
            return RunningEnter::Waiting;
        }
        if !self.share_drafts.items(&self.session_id).is_empty() || self.clipboard_image_pending {
            return RunningEnter::HoldAttachments;
        }
        if !input.is_empty() || !self.attachments.is_empty() {
            RunningEnter::Enqueue
        } else if !self.dsh_next_turn_items().is_empty() {
            RunningEnter::Promote
        } else {
            RunningEnter::Empty
        }
    }

    pub(super) fn handle_running_enter(&mut self, key: KeyEvent) -> bool {
        if key.code != KeyCode::Enter {
            return false;
        }
        if self.running && key.modifiers == KeyModifiers::CONTROL && self.dsh.is_some() {
            self.steer_dsh_composer();
            return true;
        }
        let next_step = self.running && key.modifiers == KeyModifiers::CONTROL;
        if !key.modifiers.is_empty() && !next_step {
            return false;
        }
        match self.running_enter() {
            RunningEnter::Legacy => return false,
            RunningEnter::Enqueue if next_step => {
                self.enqueue_local_composer(InputPlacement::NextStep)
            }
            RunningEnter::Enqueue => self.change_next_turn_queue(true),
            RunningEnter::Promote if !next_step => self.promote_queue_head(),
            RunningEnter::Waiting => self.flash_message(UiMessage::new("tui.queue_waiting")),
            RunningEnter::Offline => self.flash_message(UiMessage::new("tui.queue_offline")),
            RunningEnter::HoldAttachments => {
                self.flash_message(UiMessage::new("tui.queue_text_only_draft_kept"))
            }
            _ => {}
        }
        true
    }

    fn promote_queue_head(&mut self) {
        if self.dsh.is_some() {
            self.promote_dsh_next_turn();
        } else if let Some(item) = self
            .local_pending_queue()
            .items
            .into_iter()
            .find(eligible_next_turn)
        {
            self.change_pending_queue_item(&item, "interject", None);
        }
    }

    pub(super) fn can_recall_next_turn(&self) -> bool {
        if self.dsh.is_some() {
            return !self.dsh_queue_busy()
                && self
                    .dsh_next_turn_items()
                    .first()
                    .is_some_and(|item| item.text().is_some());
        }
        self.native
            .as_ref()
            .is_none_or(|native| native.online && !native.queue_pending)
            && (self.has_pending_queue_item(None) || self.pending_recall_retry().is_some())
    }

    pub(super) fn handle_next_turn_key(&mut self, key: KeyEvent) -> bool {
        let enqueue = self.bindings.matches(keymap::Action::QueueAdd, key);
        let recall = self.bindings.matches(keymap::Action::QueueRecall, key);
        if !enqueue && !recall {
            return false;
        }
        self.change_next_turn_queue(enqueue);
        true
    }

    fn change_next_turn_queue(&mut self, enqueue: bool) {
        if self.dsh.is_some() {
            if enqueue {
                self.enqueue_dsh_next_turn();
            } else if self.retry_pending_recall() {
                return;
            } else if let Some(item) = self.dsh_next_turn_items().first() {
                self.select_dsh_pending_input(&item.id, true);
            }
        } else if enqueue {
            if self.running_enter() == RunningEnter::Enqueue {
                self.enqueue_local_composer(InputPlacement::NextTurn);
            } else {
                self.flash_message(UiMessage::new("tui.queue_hint"));
            }
        } else if let Some(item) = self
            .local_pending_queue()
            .items
            .into_iter()
            .rev()
            .find(|item| item.phase == "queued")
        {
            self.recall_local_queue_item(&item);
        }
    }

    fn enqueue_local_composer(&mut self, placement: InputPlacement) {
        if self.native.is_some() {
            let text = self.input.take();
            if placement == InputPlacement::NextStep {
                self.submit_native_next_step(text);
            } else {
                self.submit_native(text);
            }
            return;
        }
        let Some(app) = &self.application else { return };
        let message = crate::message::PendingMessage::from_front_end(
            self.input.expanded_text(),
            Some(uuid::Uuid::new_v4().to_string()),
            self.attachments.paths(),
        )
        .with_summary_locale(self.locale.locale);
        match app.enqueue_terminal_input(message, placement) {
            Ok(()) => {
                self.input.take();
                self.attachments.clear();
                self.refresh_dsh_workbench_queue();
                self.flash_message(UiMessage::new("tui.queue_added"));
            }
            Err(error) => self.flash_message(error.presentation()),
        }
    }

    pub(super) fn dispatch_next_turn(&mut self) {
        let queue = self.local_pending_queue();
        if !queue.paused
            && let Some(item) = queue.items.first()
        {
            self.start_text_run_kind(item.text.clone(), true);
        }
    }

    pub(super) fn next_turn_summary(&self) -> Option<String> {
        let (count, text) = if self.dsh.is_some() {
            let pending = self.dsh_next_turn_items();
            let first = pending.first()?;
            (pending.len(), first.text().unwrap_or_default())
        } else if let Some(native) = &self.native {
            let pending = native.host_pending_inputs.as_ref()?;
            (
                pending.items.len(),
                pending.items.first()?.text.chars().take(35).collect(),
            )
        } else {
            self.application.as_ref()?.pending_input_summary()?
        };
        let text = if text.is_empty() {
            self.locale.text("tui.dsh_queue_attachments")
        } else {
            &text
        };
        let preview: String = text
            .chars()
            .take(35)
            .map(|ch| if ch == '\n' { ' ' } else { ch })
            .collect();
        Some(
            self.locale.render(
                &UiMessage::new("tui.queue_summary")
                    .arg("value1", count)
                    .arg("preview", preview),
            ),
        )
    }
}

fn eligible_next_turn(item: &PendingInputView) -> bool {
    item.phase == "queued" && item.placement == InputPlacement::NextTurn
}
