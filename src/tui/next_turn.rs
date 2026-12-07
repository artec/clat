//! Thin queue controls; core/host owns lifecycle and admission.
use super::*;
use crossterm::event::{KeyCode, KeyEvent};
use serde_json::json;

#[derive(Clone)]
pub(super) struct SelectedQueueRetry {
    pub operation: String,
    pub item_id: String,
    pub session: String,
    pub selection: u64,
    pub recall: bool,
    pub text: String,
}

#[derive(Clone)]
pub(super) struct PromotionRequest {
    pub(super) operation: String,
    session: String,
    item: String,
    run: u64,
}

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
    pub(super) fn running_enter(&self) -> RunningEnter {
        if self.running && self.dsh.as_ref().is_some_and(|dsh| dsh.is_typert()) {
            return self.dsh_running_enter();
        }
        if !self.running || self.dsh.is_some() || self.dsh_connect.is_some() {
            return RunningEnter::Legacy;
        }
        let text = self.input.text();
        // 斜杠命令不进下一轮队列：即便运行中途 Host 掉线或取消在途，
        // /exit、/quit、/reconnect 也必须直接交回常规提交路径处理。
        if text.trim_start().starts_with('/') {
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
        if !self.attachments.is_empty()
            || !self.share_drafts.items(&self.session_id).is_empty()
            || self.clipboard_image_pending
        {
            return RunningEnter::HoldAttachments;
        }
        if !text.trim().is_empty() {
            return RunningEnter::Enqueue;
        }
        let promotable = match &self.native {
            Some(native) => {
                native.online && native.queue_run.is_some() && !native.next_turn.is_empty()
            }
            None => {
                self.run_handle
                    .as_ref()
                    .is_some_and(|run| !run.is_finished() && run.replay_before_seq().is_some())
                    && self
                        .application
                        .as_ref()
                        .is_some_and(|app| app.next_turn_head().is_some())
            }
        };
        if text.is_empty() && promotable && !self.cancel_requested {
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
        if self.running
            && key.code == KeyCode::Enter
            && key.modifiers == KeyModifiers::CONTROL
            && self.dsh.as_ref().is_some_and(|dsh| dsh.is_typert())
        {
            self.steer_dsh_composer();
            return true;
        }
        if key.code != KeyCode::Enter || !key.modifiers.is_empty() {
            return false;
        }
        match self.running_enter() {
            RunningEnter::Legacy => return false,
            RunningEnter::Enqueue => self.change_next_turn_queue(true),
            RunningEnter::Promote => self.promote_queue_head(),
            RunningEnter::Waiting => self.flash_message(UiMessage::new("tui.queue_waiting")),
            RunningEnter::Offline => self.flash_message(UiMessage::new("tui.queue_offline")),
            RunningEnter::HoldAttachments => {
                self.flash_message(UiMessage::new("tui.queue_text_only_draft_kept"))
            }
            RunningEnter::Empty => {}
        }
        true
    }

    fn promote_queue_head(&mut self) {
        if self.dsh.is_some() {
            self.promote_dsh_next_turn();
            return;
        }
        if self.native.is_some() {
            self.promote_native_queue_head();
            return;
        }
        let Some(application) = self.application.as_mut() else {
            return;
        };
        let Some(handle) = self.run_handle.as_ref() else {
            return;
        };
        let (Some(session), Some(run), Some(item)) = (
            handle.session_id(),
            handle.replay_before_seq(),
            application.next_turn_head().map(|(_, item)| item.clone()),
        ) else {
            return;
        };
        let operation = uuid::Uuid::new_v4().to_string();
        match application.promote_next_turn(&operation, &item.id, session.as_str(), run) {
            Ok(()) => {
                self.conversation.push_pending_steering(item.text);
                self.flash_message(UiMessage::new("tui.queue_promoted"));
            }
            Err(error) => self.flash_message(error.presentation()),
        }
    }

    fn promote_native_queue_head(&mut self) {
        let (Some(native), Some(session), Some(ui)) = (
            &mut self.native,
            self.session_id.as_ref(),
            self.event_sender.clone(),
        ) else {
            return;
        };
        let (Some(run), Some(head)) = (native.queue_run, native.next_turn.first()) else {
            return;
        };
        let request = native
            .queue_promotion
            .take()
            .filter(|pending| {
                pending.session == session.as_str() && pending.item == head.id && pending.run == run
            })
            .unwrap_or_else(|| PromotionRequest {
                operation: uuid::Uuid::new_v4().to_string(),
                session: session.as_str().to_owned(),
                item: head.id.clone(),
                run,
            });
        native.queue_promotion = Some(request.clone());
        let (client, epoch, selection) = (native.client.clone(), native.epoch, native.selection);
        native.queue_pending = true;
        thread::spawn(move || {
            let result = client.call("queue.promote", &json!({
                "operationId": request.operation, "itemId": request.item, "session": request.session,
                "expectedRun": request.run, "expected_selection_generation": selection,
            })).map_err(|error| error.to_string());
            let _ = ui.send(UiEvent::Native(native::NativeEvent::PromotedNextTurn(
                epoch, selection, request, result,
            )));
        });
    }

    pub(super) fn native_queue_promoted(
        &mut self,
        epoch: u64,
        selection: u64,
        request: PromotionRequest,
        result: Result<serde_json::Value, String>,
    ) {
        let Some(native) = self.native.as_mut().filter(|native| native.epoch == epoch) else {
            return;
        };
        native.queue_pending = false;
        if result.is_ok() {
            native.queue_promotion = None;
        }
        if native.selection == selection {
            match result {
                Ok(_) => {
                    if self.running && native.queue_run == Some(request.run) {
                        native.next_turn.retain(|item| item.id != request.item);
                    }
                    self.flash_message(UiMessage::new("tui.queue_promoted"));
                }
                Err(error) => self.flash_message(
                    UiMessage::new("tui.message_queue_operation_failed_value").arg("error", error),
                ),
            }
        }
        self.refresh_native();
    }
}

impl App {
    pub(super) fn can_recall_next_turn(&self) -> bool {
        if self.dsh.is_some() {
            return !self.dsh_queue_busy()
                && self
                    .dsh_next_turn_items()
                    .first()
                    .is_some_and(|item| item.text().is_some());
        }
        if let Some(native) = &self.native {
            native.online && !native.queue_pending && !native.next_turn.is_empty()
        } else {
            self.application
                .as_ref()
                .is_some_and(|app| app.next_turn_head().is_some())
        }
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
        if self.dsh.as_ref().is_some_and(|dsh| dsh.is_typert()) {
            if enqueue {
                self.enqueue_dsh_next_turn();
            } else if let Some(item) = self.dsh_next_turn_items().first() {
                self.select_dsh_next_turn(&item.id, true);
            }
            return;
        }
        if self.dsh.is_some() {
            self.flash_message(UiMessage::new("tui.queue_backend"));
            return;
        }
        if enqueue
            && (!self.running
                || !self.attachments.is_empty()
                || !self.share_drafts.items(&self.session_id).is_empty()
                || self.input.expanded_text().trim().is_empty())
        {
            self.flash_message(UiMessage::new("tui.queue_hint"));
            return;
        }
        if self.native.is_some() {
            self.native_next_turn(enqueue);
            return;
        }
        let Some(app) = &mut self.application else {
            return;
        };
        if enqueue {
            let text = self.input.expanded_text();
            match app.enqueue_next_turn(uuid::Uuid::new_v4().to_string(), text) {
                Ok(()) => {
                    self.input.take();
                    self.flash_message(UiMessage::new("tui.queue_added"));
                }
                Err(error) => self.flash_status(error.to_string()),
            }
        } else if let Some(item) = app.recall_next_turn() {
            self.input.prepend_recalled_line(&item.text);
            self.flash_message(UiMessage::new("tui.queue_recall_edit"));
        }
    }

    pub(super) fn select_next_turn(
        &mut self,
        item: &crate::application::NextTurnItem,
        recall: bool,
    ) {
        if self.dsh.is_some() {
            self.select_dsh_next_turn(&item.id, recall);
            return;
        }
        if let Some(native) = &mut self.native {
            if !native.online || native.queue_pending {
                self.flash_message(UiMessage::new("tui.queue_offline"));
                return;
            }
            let Some(session) = self.session_id.as_ref().map(|id| id.as_str().to_owned()) else {
                return;
            };
            if native.selected_queue_retry.as_ref().is_some_and(|retry| {
                retry.session != session || retry.item_id != item.id || retry.recall != recall
            }) {
                self.flash_message(UiMessage::new("tui.queue_retry_pending"));
                return;
            }
            let retry = native
                .selected_queue_retry
                .get_or_insert_with(|| SelectedQueueRetry {
                    operation: uuid::Uuid::new_v4().to_string(),
                    item_id: item.id.clone(),
                    session,
                    selection: native.selection,
                    recall,
                    text: item.text.clone(),
                });
            retry.selection = native.selection;
            let retry = retry.clone();
            let (client, epoch, ui) = (
                native.client.clone(),
                native.epoch,
                self.event_sender.clone(),
            );
            let Some(ui) = ui else { return };
            native.queue_pending = true;
            thread::spawn(move || {
                let result = client.call("queue.select", &json!({
                    "operationId":retry.operation, "itemId":retry.item_id,
                    "session":retry.session, "expected_selection_generation":retry.selection,
                })).map_err(|error| error.to_string());
                let _ = ui.send(UiEvent::Native(native::NativeEvent::SelectedNextTurn {
                    epoch,
                    operation: retry.operation,
                    selection: retry.selection,
                    session: retry.session,
                    recall: retry.recall,
                    result,
                }));
            });
            return;
        }
        let Some(application) = &mut self.application else {
            return;
        };
        let operation = uuid::Uuid::new_v4().to_string();
        match application.recall_selected_next_turn(&operation, &item.id) {
            Ok(Some(selected)) => {
                if recall {
                    self.input.prepend_recalled_line(&selected.text);
                }
                self.flash_message(UiMessage::new(if recall {
                    "tui.queue_recalled"
                } else {
                    "tui.queue_removed"
                }));
            }
            Ok(None) => self.flash_message(UiMessage::new("tui.queue_item_missing")),
            Err(error) => self.flash_message(error.presentation()),
        }
    }

    pub(super) fn selected_next_turn_reply(
        &mut self,
        epoch: u64,
        operation: String,
        selection: u64,
        session: String,
        recall: bool,
        result: Result<serde_json::Value, String>,
    ) {
        let Some(native) = &mut self.native else {
            return;
        };
        if !native
            .selected_queue_retry
            .as_ref()
            .is_some_and(|retry| retry.operation == operation)
        {
            return;
        }
        if result.is_ok() {
            native.selected_queue_retry = None;
        }
        let same_view = native.epoch == epoch && native.selection == selection;
        if recall && result.as_ref().is_ok_and(|value| value["item"].is_object()) {
            self.native_next_turn_reply(
                (epoch, selection, Some(session)),
                String::new(),
                true,
                result,
            );
            return;
        }
        if native.epoch == epoch {
            native.queue_pending = false;
        }
        if same_view {
            match result {
                Ok(value) if value["item"].is_object() => {
                    self.flash_message(UiMessage::new("tui.queue_removed"))
                }
                Ok(_) => self.flash_message(UiMessage::new("tui.queue_item_missing")),
                Err(error) => self.flash_message(
                    UiMessage::new("tui.message_queue_operation_failed_value").arg("error", error),
                ),
            }
        }
        self.refresh_native();
    }

    pub(super) fn dispatch_next_turn(&mut self) {
        if let Some(item) = self
            .application
            .as_ref()
            .and_then(|app| app.next_turn_queue().first().cloned())
        {
            self.start_text_run_kind(item.text, true);
        }
    }

    pub(super) fn next_turn_summary(&self) -> Option<String> {
        let dsh_items;
        let (count, first) = if let Some(native) = &self.native {
            (native.next_turn.len(), native.next_turn.first()?)
        } else if self.dsh.is_some() {
            dsh_items = self.dsh_workbench_queue();
            (dsh_items.len(), dsh_items.first()?)
        } else {
            self.application.as_ref()?.next_turn_head()?
        };
        let preview: String = first
            .text
            .chars()
            .take(35)
            .map(|ch| if ch == '\n' { ' ' } else { ch })
            .collect();
        Some(
            self.locale.render(
                &UiMessage::new("tui.queue_summary")
                    .arg("value1", count.to_string())
                    .arg("preview", (preview).to_string()),
            ),
        )
    }

    fn native_next_turn(&mut self, enqueue: bool) {
        let (Some(native), Some(ui)) = (&mut self.native, self.event_sender.clone()) else {
            return;
        };
        if !native.online || native.queue_pending {
            self.flash_message(UiMessage::new("tui.queue_offline"));
            return;
        }
        let text = if enqueue {
            self.input.take()
        } else {
            String::new()
        };
        let current_session = self.session_id.as_ref().map(|id| id.as_str().to_owned());
        let (id, selection, session) = if enqueue {
            let retry = native
                .queue_retry
                .get_or_insert_with(|| (text.clone(), uuid::Uuid::new_v4().to_string()));
            if retry.0 != text {
                *retry = (text.clone(), uuid::Uuid::new_v4().to_string());
            }
            (retry.1.clone(), native.selection, current_session)
        } else {
            native
                .recall_retry
                .get_or_insert_with(|| {
                    (
                        uuid::Uuid::new_v4().to_string(),
                        native.selection,
                        current_session,
                    )
                })
                .clone()
        };
        let params =
            json!({"text":text,"clientMessageId":id,"expected_selection_generation":selection});
        native.queue_pending = true;
        let (client, epoch) = (native.client.clone(), native.epoch);
        thread::spawn(move || {
            let result = client.call(
                if enqueue {
                    "queue.enqueue"
                } else {
                    "queue.recall"
                },
                &params,
            );
            let _ = ui.send(UiEvent::Native(native::NativeEvent::NextTurn(
                epoch, selection, session, text, !enqueue, result,
            )));
        });
    }

    pub(super) fn native_next_turn_reply(
        &mut self,
        identity: (u64, u64, Option<String>),
        text: String,
        recall: bool,
        result: Result<serde_json::Value, String>,
    ) {
        let Some(native) = &mut self.native else {
            return;
        };
        let (epoch, selection, session) = identity;
        if native.duplicate_queue_recall(recall, &result) {
            if native.epoch == epoch {
                native.queue_pending = false;
            }
            return;
        }
        if native.epoch != epoch || native.selection != selection {
            if native.epoch == epoch {
                native.queue_pending = false;
            }
            if recall && result.is_ok() {
                native.recall_retry = None;
            }
            let recovered = match &result {
                Ok(value) if recall => value["item"]["text"].as_str().map(str::to_owned),
                Err(_) if !text.is_empty() => Some(text),
                _ => None,
            };
            if let Some(text) = recovered {
                native.queue_recovered.push((session, text));
            }
            self.restore_native_queue_drafts();
            return;
        }
        native.queue_pending = false;
        match result {
            Ok(value) => {
                if recall {
                    native.recall_retry = None;
                } else {
                    native.queue_retry = None;
                }
                if recall && let Some(text) = value["item"]["text"].as_str() {
                    self.input.prepend_recalled_line(text);
                }
                self.flash_status(if recall {
                    self.locale.text("tui.queue_recalled")
                } else {
                    self.locale.text("tui.queue_added")
                });
            }
            Err(error) => {
                self.input.prepend_recalled_line(&text);
                self.flash_message(
                    UiMessage::new("tui.message_queue_operation_failed_value")
                        .arg("error", (error).to_string()),
                );
            }
        }
        self.refresh_native();
    }
    pub(super) fn restore_native_queue_drafts(&mut self) {
        let Some(native) = &mut self.native else {
            return;
        };
        let session = self.session_id.as_ref().map(|id| id.as_str().to_owned());
        let mut retained = Vec::new();
        for (owner, text) in native.queue_recovered.drain(..) {
            if owner == session {
                self.input.prepend_recalled_line(&text);
            } else {
                retained.push((owner, text));
            }
        }
        native.queue_recovered = retained;
    }
}

impl native::NativeState {
    // A reconnect can deliver both the old reply and its same-id replay.
    fn duplicate_queue_recall(
        &mut self,
        recall: bool,
        result: &Result<serde_json::Value, String>,
    ) -> bool {
        let Some(id) = result
            .as_ref()
            .ok()
            .filter(|_| recall)
            .and_then(|value| value["item"]["id"].as_str())
        else {
            return false;
        };
        if self.recalled_queue_items.iter().any(|seen| seen == id) {
            return true;
        }
        self.recalled_queue_items.push_back(id.to_owned());
        if self.recalled_queue_items.len() > 64 {
            self.recalled_queue_items.pop_front();
        }
        false
    }
}
