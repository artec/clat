//! Process-local human followups. Only normal run admission creates durable facts.
use super::{
    ApplicationError, ApplicationRunRequest, RunHandle, SteerOutcome, TrustedProjectApplication,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct NextTurnItem {
    pub id: String,
    pub text: String,
}

pub(super) struct PromotionReceipt {
    operation: String,
    item: String,
    session: String,
    run: u64,
}

impl TrustedProjectApplication {
    pub(super) fn clear_session_transient_inputs(&mut self) {
        self.cancel_workflow_continuation();
        self.invoked_skill = None;
        self.tools.clear_capabilities();
    }

    pub(super) fn reject_next_turn_session_switch(&self) -> Result<(), ApplicationError> {
        self.flush_input_references()?;
        if !self.transient_inputs.queue.is_empty() {
            return Err(ApplicationError::presented(crate::i18n::UiMessage::new(
                "input.switch_blocked",
            )));
        }
        if !self.transient_inputs.next_turn.is_empty()
            || !self.transient_inputs.promoted_next_turn.is_empty()
        {
            return Err(ApplicationError::new(
                "recall queued next-turn messages before switching sessions",
            ));
        }
        self.reject_session_switch_while_busy()
    }

    pub fn next_turn_queue(&self) -> Vec<NextTurnItem> {
        self.transient_inputs.next_turn.iter().cloned().collect()
    }

    pub fn next_turn_head(&self) -> Option<(usize, &NextTurnItem)> {
        self.transient_inputs
            .next_turn
            .front()
            .map(|item| (self.transient_inputs.next_turn.len(), item))
    }

    pub fn enqueue_next_turn(&mut self, id: String, text: String) -> Result<(), ApplicationError> {
        if id.is_empty() || id.len() > 200 || text.trim().is_empty() {
            return Err(ApplicationError::new(
                "queue requires a bounded id and non-empty text",
            ));
        }
        if let Some(existing) = self
            .transient_inputs
            .next_turn
            .iter()
            .chain(&self.transient_inputs.promoted_next_turn)
            .find(|item| item.id == id)
        {
            return if existing.text == text {
                Ok(())
            } else {
                Err(ApplicationError::new("queue id already has different text"))
            };
        }
        if let Some(record) = self.committed_admission(&id) {
            return if record.request_digest.as_deref()
                == Some(
                    crate::message::PendingMessage::from_front_end(text, Some(id), Vec::new())
                        .request_digest()
                        .as_str(),
                ) {
                Ok(())
            } else {
                Err(ApplicationError::new(
                    "queue id already committed with different text",
                ))
            };
        }
        if !self
            .active_run
            .as_ref()
            .is_some_and(|run| !run.is_finished() && !run.steering().is_sealed())
        {
            return Err(ApplicationError::new(
                "queue requires an active run; send normally while idle",
            ));
        }
        if self.transient_inputs.next_turn.len() + self.transient_inputs.promoted_next_turn.len()
            >= 64
            || text.len() > 64 * 1024
        {
            return Err(ApplicationError::new(
                "next-turn queue limit reached; draft retained",
            ));
        }
        self.transient_inputs
            .next_turn
            .push_back(NextTurnItem { id, text });
        Ok(())
    }

    /// The operation identifies a user gesture, so a lost reply cannot promote a later queue item.
    pub fn next_turn_promotion_receipt(
        &self,
        operation: &str,
        item: &str,
        session: &str,
        run: u64,
    ) -> Option<bool> {
        self.transient_inputs
            .promotion_receipts
            .iter()
            .find(|receipt| receipt.operation == operation)
            .map(|receipt| receipt.item == item && receipt.session == session && receipt.run == run)
    }

    /// Convert exactly the visible head through the same admission as ordinary in-run steering.
    pub fn promote_next_turn(
        &mut self,
        operation: &str,
        item: &str,
        session: &str,
        run: u64,
    ) -> Result<(), ApplicationError> {
        if let Some(same) = self.next_turn_promotion_receipt(operation, item, session, run) {
            return if same {
                Ok(())
            } else {
                Err(ApplicationError::new(
                    "queue promotion operation already used",
                ))
            };
        }
        if operation.is_empty() || operation.len() > 200 {
            return Err(ApplicationError::new("invalid queue promotion operation"));
        }
        if !self.selected_run().is_some_and(|handle| {
            !handle.is_finished()
                && handle.replay_before_seq() == Some(run)
                && handle.session_id().is_some_and(|id| id.as_str() == session)
        }) {
            return Err(ApplicationError::new("queue promotion run changed"));
        }
        let head = self
            .transient_inputs
            .next_turn
            .front()
            .filter(|head| head.id == item)
            .ok_or_else(|| ApplicationError::new("queue promotion head changed"))?;
        let message = crate::message::PendingMessage::from_front_end(
            head.text.clone(),
            Some(head.id.clone()),
            Vec::new(),
        );
        match self.steer(message) {
            SteerOutcome::Queued { .. } => {}
            SteerOutcome::NotRunning { .. } => {
                return Err(ApplicationError::new("queue promotion run ended"));
            }
            SteerOutcome::Refused { reason, .. } => return Err(ApplicationError::new(reason)),
        }
        let head = self
            .transient_inputs
            .next_turn
            .pop_front()
            .expect("admitted queue head");
        self.transient_inputs.promoted_next_turn.push(head);
        let receipts = &mut self.transient_inputs.promotion_receipts;
        receipts.push_back(PromotionReceipt {
            operation: operation.to_owned(),
            item: item.to_owned(),
            session: session.to_owned(),
            run,
        });
        if receipts.len() > 128 {
            receipts.pop_front();
        }
        Ok(())
    }

    /// Recall transfers custody to the caller. Settlement must not also restore that item.
    pub fn release_recalled_promotion(&mut self, id: &str) -> bool {
        let before = self.transient_inputs.promoted_next_turn.len();
        self.transient_inputs
            .promoted_next_turn
            .retain(|item| item.id != id);
        self.transient_inputs.promoted_next_turn.len() != before
    }

    /// Called once the run's worker has settled and the journal commit point is observable.
    /// A recovered head waits for an explicit action instead of being dispatched automatically.
    pub fn settle_promoted_next_turn(&mut self) -> bool {
        let promoted = std::mem::take(&mut self.transient_inputs.promoted_next_turn);
        let mut restored = false;
        for item in promoted.into_iter().rev() {
            if self.committed_admission(&item.id).is_none() {
                self.transient_inputs.next_turn.push_front(item);
                restored = true;
            }
        }
        restored
    }

    pub fn recall_next_turn(&mut self) -> Option<NextTurnItem> {
        self.transient_inputs.next_turn.pop_back()
    }

    /// A read-only receipt replay, including an acknowledged empty queue.
    pub fn recalled_next_turn_receipt(&self, id: &str) -> Option<Option<NextTurnItem>> {
        self.transient_inputs
            .recalled_next_turn
            .iter()
            .find(|(key, _)| key == id)
            .map(|(_, item)| item.clone())
    }

    pub fn recall_next_turn_once(
        &mut self,
        id: String,
    ) -> Result<Option<NextTurnItem>, ApplicationError> {
        if id.is_empty() || id.len() > 200 {
            return Err(ApplicationError::new("recall requires a bounded id"));
        }
        if let Some((_, item)) = self
            .transient_inputs
            .recalled_next_turn
            .iter()
            .find(|(key, _)| key == &id)
        {
            return Ok(item.clone());
        }
        let item = self.recall_next_turn();
        self.transient_inputs
            .recalled_next_turn
            .push_back((id, item.clone()));
        if self.transient_inputs.recalled_next_turn.len() > 64 {
            self.transient_inputs.recalled_next_turn.pop_front();
        }
        Ok(item)
    }

    /// Return a selected-item receipt only for its original session and target.
    pub fn selected_next_turn_receipt(
        &self,
        operation_id: &str,
        item_id: &str,
        session: &str,
    ) -> Option<Option<NextTurnItem>> {
        self.transient_inputs
            .selected_next_turn_receipts
            .iter()
            .find(|(id, item, owner, _)| {
                id == operation_id && item == item_id && owner.as_deref() == Some(session)
            })
            .map(|(_, _, _, result)| result.clone())
    }

    /// Remove only the requested queued item and replay the same result on retries.
    pub fn recall_selected_next_turn(
        &mut self,
        operation_id: &str,
        item_id: &str,
    ) -> Result<Option<NextTurnItem>, ApplicationError> {
        if operation_id.is_empty()
            || operation_id.len() > 200
            || item_id.is_empty()
            || item_id.len() > 200
        {
            return Err(ApplicationError::new(
                "queue operation requires bounded identifiers",
            ));
        }
        let session = self.current_session_id().map(|id| id.to_string());
        if let Some((_, previous_item_id, previous_session, result)) = self
            .transient_inputs
            .selected_next_turn_receipts
            .iter()
            .find(|(id, _, _, _)| id == operation_id)
        {
            if previous_item_id != item_id || previous_session != &session {
                return Err(ApplicationError::new("queue operation id already used"));
            }
            return Ok(result.clone());
        }
        let item = self
            .transient_inputs
            .next_turn
            .iter()
            .position(|item| item.id == item_id)
            .and_then(|position| self.transient_inputs.next_turn.remove(position));
        self.transient_inputs
            .selected_next_turn_receipts
            .push_back((
                operation_id.to_owned(),
                item_id.to_owned(),
                session,
                item.clone(),
            ));
        if self.transient_inputs.selected_next_turn_receipts.len() > 64 {
            self.transient_inputs
                .selected_next_turn_receipts
                .pop_front();
        }
        Ok(item)
    }

    /// Keep pre-commit failures retryable, but never resend committed input.
    pub fn start_next_turn(
        &mut self,
        mut request: ApplicationRunRequest,
    ) -> Result<RunHandle, ApplicationError> {
        let item = self
            .transient_inputs
            .next_turn
            .front()
            .cloned()
            .ok_or_else(|| ApplicationError::new("next-turn queue is empty"))?;
        request.message =
            crate::message::PendingMessage::from_front_end(item.text, Some(item.id), Vec::new());
        let result = self.start_run(request);
        if result.is_ok()
            || result
                .as_ref()
                .err()
                .and_then(|error| error.admission_receipt())
                .is_some_and(|receipt| receipt.state == crate::message::AdmissionState::Committed)
        {
            self.transient_inputs.next_turn.pop_front();
        }
        result
    }
}
