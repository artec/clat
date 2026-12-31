//! Ephemeral followups: never journaled, never automatically submitted.
use super::*;
use crate::plugins::services::UtilityTask;
use serde::{Deserialize, Serialize};

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct FollowupReply {
    pub run_id: String,
    pub status: String,
    pub items: Vec<String>,
}
#[derive(Default)]
pub(super) struct FollowupStore {
    sessions: std::collections::BTreeMap<SessionId, FollowupSlot>,
}
#[derive(Default)]
struct FollowupSlot {
    run: String,
    seq: Option<u64>,
    attempted: bool,
    reply: FollowupReply,
    cancel: crate::CancelToken,
}
pub struct PreparedFollowups {
    suggestion: super::suggestion::PreparedPromptSuggestion,
    store: Arc<Mutex<FollowupStore>>,
    run: String,
    session: SessionId,
    cancel: crate::CancelToken,
}
impl TrustedProjectApplication {
    pub fn register_followup_run(&self, run: &str, completed: bool) {
        if self.utility.is_none() {
            return;
        }
        let Some(session) = self.current_session_id() else {
            return;
        };
        let mut store = self.followups.lock().expect("followups");
        if let Some(old) = store.sessions.remove(&session) {
            old.cancel.cancel();
        }
        if completed {
            // Bound ephemeral memory independently of the durable conversation catalog.
            if store.sessions.len() >= 64
                && let Some(key) = store.sessions.keys().next().cloned()
                && let Some(old) = store.sessions.remove(&key)
            {
                old.cancel.cancel();
            }
            store.sessions.insert(
                session,
                FollowupSlot {
                    run: run.into(),
                    seq: self.followup_content_seq(),
                    reply: FollowupReply {
                        run_id: run.into(),
                        status: "empty".into(),
                        items: vec![],
                    },
                    ..FollowupSlot::default()
                },
            );
        }
    }
    pub fn followup_snapshot(&self) -> FollowupReply {
        if self.utility.is_none()
            || !self.pending_inputs().items.is_empty()
            || self.pending_inputs().interrupting
        {
            return FollowupReply::default();
        }
        let Some(session) = self.current_session_id() else {
            return FollowupReply::default();
        };
        let mut store = self.followups.lock().expect("followups");
        let Some(slot) = store.sessions.get_mut(&session) else {
            return FollowupReply::default();
        };
        if slot.seq != self.followup_content_seq() || !self.utility_enabled(UtilityTask::Followups)
        {
            slot.cancel.cancel();
            slot.reply.status = "empty".into();
            slot.reply.items.clear();
            return FollowupReply::default();
        }
        slot.reply.clone()
    }
    fn followup_content_seq(&self) -> Option<u64> {
        // Selection/title metadata can advance the journal without a new conversation turn.
        self.session_message_outline()
            .ok()?
            .last()
            .map(|item| item.seq)
    }
    pub(super) fn cancel_followups(&self) {
        for slot in self
            .followups
            .lock()
            .expect("followups")
            .sessions
            .values_mut()
        {
            slot.cancel.cancel();
            slot.reply.status = "empty".into();
            slot.reply.items.clear();
        }
    }
    pub fn prepare_followups(
        &mut self,
        run: &str,
        retry: bool,
    ) -> Result<Option<PreparedFollowups>, ApplicationError> {
        self.utility_service()?;
        if self.workflow_ready()
            || !self.pending_inputs().items.is_empty()
            || self.pending_inputs().interrupting
        {
            return Ok(None);
        }
        let snapshot = self.followup_snapshot();
        if snapshot.run_id != run || run.is_empty() {
            return Ok(None);
        }
        let session = self.current_session_id().expect("snapshot session");
        let mut store = self.followups.lock().expect("followups");
        let slot = store.sessions.get_mut(&session).expect("snapshot slot");
        if slot.attempted && !(retry && slot.reply.status == "failed") {
            return Ok(None);
        }
        // Preparation checks run/compaction and freezes the bounded conversation.
        drop(store);
        let suggestion = self.prepare_suggestion(UtilityTask::Followups)?;
        store = self.followups.lock().expect("followups");
        let Some(slot) = store.sessions.get_mut(&session) else {
            return Ok(None);
        };
        if slot.run != run {
            return Ok(None);
        }
        slot.attempted = true;
        slot.reply.status = "pending".into();
        Ok(Some(PreparedFollowups {
            suggestion,
            store: Arc::clone(&self.followups),
            run: run.into(),
            session,
            cancel: slot.cancel.clone(),
        }))
    }
}
impl PreparedFollowups {
    pub fn generate(self) -> FollowupReply {
        let _ = self.suggestion.execute(&self.cancel, |result| {
            let result = result.and_then(|output| parse_followups(&output.text));
            let mut store = self.store.lock().expect("followups");
            let Some(slot) = store.sessions.get_mut(&self.session) else {
                return;
            };
            if slot.run != self.run || self.cancel.is_cancelled() {
                return;
            }
            match result {
                Ok(items) => {
                    slot.reply.items = items;
                    slot.reply.status = "ready".into();
                }
                Err(_) => slot.reply.status = "failed".into(),
            }
        });
        self.store
            .lock()
            .expect("followups")
            .sessions
            .get(&self.session)
            .filter(|slot| slot.run == self.run && !self.cancel.is_cancelled())
            .map(|slot| slot.reply.clone())
            .unwrap_or_default()
    }
}
fn parse_followups(text: &str) -> Result<Vec<String>, String> {
    let values: Vec<String> = serde_json::from_str(text).map_err(|_| "invalid followups")?;
    if values.is_empty() {
        return Ok(Vec::new());
    }
    let mut items = Vec::new();
    for value in values.into_iter().take(12) {
        let text = value.trim().to_owned();
        if text.chars().count() > 300 {
            continue;
        }
        if !text.is_empty() && !items.contains(&text) {
            items.push(text);
        }
        if items.len() == 3 {
            break;
        }
    }
    if items.is_empty() {
        return Err("empty followups".into());
    }
    Ok(items)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn followups_require_a_bounded_text_array_and_remove_duplicates() {
        assert_eq!(
            parse_followups(r#"[" next ","next","","another","third","fourth"]"#).unwrap(),
            ["next", "another", "third"]
        );
        assert!(parse_followups("[]").unwrap().is_empty());
        assert!(parse_followups(&serde_json::json!(["x".repeat(301)]).to_string()).is_err());
        for invalid in ["raw model explanation", "{}", "[1]", "[\" \" ]"] {
            assert!(parse_followups(invalid).is_err());
        }
    }
}
