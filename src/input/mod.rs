//! Process-local pending input. A claim is reversible until durable admission.
//! No journal vocabulary, frontend I/O or execution policy lives in the view DTO.
use crate::message::PendingMessage;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

mod actions;
#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct SessionShareSummary {
    pub(crate) title: String,
    pub(crate) turns: usize,
    pub(crate) characters: usize,
}

#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputDraft {
    pub draft_scope_id: Option<String>,
    #[serde(default)]
    pub uploads: Vec<String>,
    #[serde(default)]
    pub references: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub session_shares: Vec<crate::application::SessionShareSelection>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) session_share_summaries: Vec<SessionShareSummary>,
    #[serde(skip)]
    pub(crate) frozen_shares: Vec<Arc<str>>,
    #[serde(skip)]
    pub(crate) terminal_sources: Vec<std::path::PathBuf>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingInputEdit {
    pub text: String,
    pub keep_uploads: Option<Vec<String>>,
    #[serde(default)]
    pub attachments: Vec<String>,
    pub draft_scope_id: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InputPlacement {
    NextTurn,
    #[default]
    NextStep,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingInputView {
    pub id: String,
    pub version: u64,
    pub phase: String,
    #[serde(default)]
    pub placement: InputPlacement,
    pub prioritized: bool,
    pub text: String,
    pub images: Vec<crate::message::AttachmentDescriptor>,
    pub draft: InputDraft,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingInputsView {
    pub session_id: Option<String>,
    pub items: Vec<PendingInputView>,
    pub paused: bool,
    pub interrupting: bool,
}

#[derive(Clone)]
pub(crate) struct Entry {
    pub view: PendingInputView,
    pub message: PendingMessage,
    bound_step: bool,
}

#[derive(Default)]
struct State {
    entries: VecDeque<Entry>,
    paused: bool,
    handoff: Option<String>,
    initial: Option<String>,
    terminal: bool,
    round: u64,
    resume_after_terminal: bool,
    receipts: VecDeque<(String, String, serde_json::Value)>,
    references: VecDeque<(String, Vec<serde_json::Value>)>,
}

impl State {
    fn accepts_round(&self, round: u64) -> bool {
        round != 0 && round == self.round && !self.terminal && !self.paused
    }
}

#[derive(Clone, Default)]
pub(crate) struct InputQueue(Arc<Mutex<State>>);

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum InputSettlement {
    Completed,
    Cancelled,
    Failed,
}

impl InputQueue {
    pub(crate) fn same_owner(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    pub(crate) fn snapshot(&self) -> PendingInputsView {
        let state = self.0.lock().expect("pending input");
        PendingInputsView {
            session_id: None,
            items: state.entries.iter().map(|e| e.view.clone()).collect(),
            paused: state.paused,
            interrupting: state.handoff.is_some(),
        }
    }

    pub(crate) fn has_queued(&self, placement: Option<InputPlacement>) -> bool {
        self.0
            .lock()
            .expect("pending input")
            .entries
            .iter()
            .any(|entry| {
                entry.view.phase == "queued" && placement.is_none_or(|p| p == entry.view.placement)
            })
    }

    pub(crate) fn summary(&self) -> Option<(usize, String)> {
        let state = self.0.lock().expect("pending input");
        let head = state.entries.front()?;
        Some((
            state.entries.len(),
            head.view.text.chars().take(35).collect(),
        ))
    }

    pub(crate) fn active_round(&self) -> Option<u64> {
        let state = self.0.lock().expect("pending input");
        state.accepts_round(state.round).then_some(state.round)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.lock().expect("pending input").entries.is_empty()
    }

    /// Seal the current run's admission boundary on the same lock as enqueue.
    pub(crate) fn seal_if_no_steer(&self) -> bool {
        let mut state = self.0.lock().expect("pending input");
        let ready = !state.paused
            && state.initial.is_none()
            && state.handoff.is_none()
            && state
                .entries
                .iter()
                .find(|e| e.view.placement == InputPlacement::NextStep)
                .is_some_and(|e| e.view.phase == "queued");
        if !ready {
            state.terminal = true;
        }
        !ready
    }

    pub(crate) fn existing(&self, id: &str) -> Option<PendingMessage> {
        self.0
            .lock()
            .expect("pending input")
            .entries
            .iter()
            .find(|e| e.view.id == id)
            .map(|e| e.message.clone())
    }

    pub(crate) fn matches_submission(
        &self,
        id: &str,
        message: &PendingMessage,
        placement: InputPlacement,
        draft: &InputDraft,
    ) -> bool {
        self.0
            .lock()
            .expect("pending input")
            .entries
            .iter()
            .any(|entry| {
                entry.view.id == id
                    && entry.message.request_digest() == message.request_digest()
                    && entry.view.placement == placement
                    && entry.view.draft.uploads == draft.uploads
                    && entry.view.draft.references == draft.references
                    && entry.view.draft.draft_scope_id == draft.draft_scope_id
            })
    }

    #[cfg(test)]
    pub(crate) fn enqueue(
        &self,
        id: String,
        message: PendingMessage,
        draft: InputDraft,
        expected_round: Option<u64>,
    ) -> Result<(), crate::ApplicationError> {
        self.enqueue_at(id, message, draft, expected_round, InputPlacement::NextStep)
    }

    pub(crate) fn enqueue_at(
        &self,
        id: String,
        message: PendingMessage,
        draft: InputDraft,
        expected_round: Option<u64>,
        placement: InputPlacement,
    ) -> Result<(), crate::ApplicationError> {
        use crate::ApplicationError;
        let mut state = self
            .0
            .lock()
            .map_err(|_| ApplicationError::from_message("pending input poisoned"))?;
        if let Some(e) = state.entries.iter().find(|e| e.view.id == id) {
            return if e.message.request_digest() == message.request_digest()
                && e.view.draft == draft
                && e.view.placement == placement
            {
                Ok(())
            } else {
                Err(ApplicationError::from_message(
                    "input id already has different content",
                ))
            };
        }
        if expected_round.is_some_and(|round| !state.accepts_round(round)) {
            return Err(ApplicationError::presented(crate::i18n::UiMessage::new(
                "input.turn_changed",
            )));
        }
        if message.client_message_id.as_deref() != Some(id.as_str()) {
            return Err(ApplicationError::from_message(
                "input id does not match its message",
            ));
        }
        if id.is_empty() || id.len() > 200 || state.entries.len() >= 64 {
            return Err(ApplicationError::from_message(
                "pending input limit reached",
            ));
        }
        let images = message
            .content
            .image_descriptors()
            .into_iter()
            .cloned()
            .collect();
        let view = PendingInputView {
            id,
            version: 1,
            phase: "queued".into(),
            placement,
            prioritized: false,
            text: message.content.plain_text(),
            images,
            draft,
        };
        if state.terminal || state.paused {
            state.resume_after_terminal = true;
        }
        state.entries.push_back(Entry {
            view,
            message,
            bound_step: placement == InputPlacement::NextStep && expected_round.is_some(),
        });
        state.paused = false;
        Ok(())
    }

    pub(crate) fn claim(&self, ordinary: bool) -> Option<PendingMessage> {
        let mut state = self.0.lock().ok()?;
        if state.paused {
            return None;
        }
        if state
            .entries
            .iter()
            .any(|entry| entry.view.phase == "claiming")
        {
            return None;
        }
        let index = match state.handoff.as_ref().or(state.initial.as_ref()) {
            Some(id) if ordinary => state.entries.iter().position(|e| &e.view.id == id)?,
            Some(_) => return None,
            None if ordinary => 0,
            None => state
                .entries
                .iter()
                .position(|entry| entry.view.placement == InputPlacement::NextStep)?,
        };
        let entry = state.entries.get_mut(index)?;
        if !matches!(entry.view.phase.as_str(), "queued" | "interrupting") {
            return None;
        }
        entry.view.phase = "claiming".into();
        let mut message = entry.message.clone();
        message
            .append_session_share_texts(entry.view.draft.frozen_shares.iter().map(AsRef::as_ref));
        Some(message)
    }

    pub(crate) fn accepts_initial(&self, message: &PendingMessage) -> bool {
        let state = self.0.lock().expect("pending input");
        let entry = message
            .client_message_id
            .as_ref()
            .and_then(|id| state.entries.iter().find(|entry| &entry.view.id == id));
        entry.is_none_or(|entry| {
            entry.view.phase == "claiming"
                && entry.message.request_digest() == message.request_digest()
        })
    }

    pub(crate) fn committed(&self, id: &str, digest: &str) -> Option<InputDraft> {
        let mut state = self.0.lock().ok()?;
        let index = state.entries.iter().position(|e| {
            e.view.id == id && e.view.phase == "claiming" && e.message.request_digest() == digest
        })?;
        let entry = state.entries.remove(index)?;
        if !entry.view.draft.references.is_empty() {
            state
                .references
                .push_back((id.to_owned(), entry.view.draft.references.clone()));
        }
        if state.handoff.as_deref() == Some(id) {
            state.handoff = None;
        }
        if state.initial.as_deref() == Some(id) {
            state.initial = None;
        }
        Some(entry.view.draft)
    }

    pub(crate) fn settled(&self, outcome: InputSettlement) {
        let mut state = self.0.lock().expect("pending input");
        let failed_handoff = outcome == InputSettlement::Failed && state.handoff.take().is_some();
        if failed_handoff {
            state.paused = true;
        }
        for entry in &mut state.entries {
            if entry.bound_step {
                entry.view.placement = InputPlacement::NextTurn;
                entry.bound_step = false;
                entry.view.prioritized = false;
            }
            if entry.view.phase == "claiming"
                || (failed_handoff && entry.view.phase == "interrupting")
            {
                entry.view.phase = "queued".into();
            }
        }
        if outcome != InputSettlement::Completed
            && state.handoff.is_none()
            && !state.resume_after_terminal
        {
            state.paused = true;
        }
    }

    pub(crate) fn pause(&self) {
        let mut state = self.0.lock().expect("pending input");
        state.paused = true;
        state.resume_after_terminal = false;
        state.handoff = None;
        state.initial = None;
        for entry in &mut state.entries {
            if entry.view.phase == "interrupting" {
                entry.view.phase = "queued".into();
            }
        }
    }

    pub(crate) fn resume_after_prompt(&self) {
        self.0.lock().expect("pending input").paused = false;
    }

    pub(crate) fn begin_run(&self) {
        let mut state = self.0.lock().expect("pending input");
        state.round = 0;
        state.terminal = false;
        state.resume_after_terminal = false;
    }

    pub(crate) fn prefer_initial(&self, id: String) {
        let mut state = self.0.lock().expect("pending input");
        if state.initial.is_none() && state.handoff.is_none() {
            state.initial = Some(id);
        }
    }

    pub(crate) fn agent_started(&self) {
        let mut state = self.0.lock().expect("pending input");
        state.round += 1;
        state.terminal = false;
    }

    pub(crate) fn terminal(&self) {
        self.0.lock().expect("pending input").terminal = true;
    }
}
