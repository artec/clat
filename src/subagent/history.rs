//! Read-only fold of already-committed lifecycle facts. Past task and output
//! text is unavailable in the lifecycle records, which store only digests.
use super::*;
use crate::session::event::SessionEvent;
use std::collections::VecDeque;

const MAX_ROWS: usize = 128;

#[derive(Clone, Default)]
pub(crate) struct SubagentHistory {
    started: VecDeque<(String, String, u64)>,
    settled: VecDeque<SubagentRunItemDto>,
}

impl SubagentHistory {
    pub(crate) fn record(&mut self, event: &SessionEvent) {
        if event.event_type != "clat/subagent" {
            return;
        }
        let data = &event.data;
        let (Some(id), Some(parent)) = (data["id"].as_str(), data["parentSessionId"].as_str())
        else {
            return;
        };
        let time = event.time.max(0) as u64;
        match data["phase"].as_str() {
            Some("start") => {
                push_bounded(&mut self.started, (id.to_owned(), parent.to_owned(), time))
            }
            Some("end") => self.record_end(id, parent, time, data),
            _ => {}
        }
    }

    fn record_end(&mut self, id: &str, parent: &str, time: u64, data: &Value) {
        let Ok(role) = serde_json::from_value(data["role"].clone()) else {
            return;
        };
        let status = match data["stopReason"].as_str() {
            Some("completed") => SubagentRunStatus::Completed,
            Some("aborted") => SubagentRunStatus::Cancelled,
            Some("error") => SubagentRunStatus::Failed,
            _ => return,
        };
        let elapsed_ms = data["elapsedMs"].as_u64();
        let started = self
            .started
            .iter()
            .position(|(key, owner, _)| key == id && owner == parent);
        let started_at_ms = started.and_then(|i| self.started.remove(i)).map_or_else(
            || time.saturating_sub(elapsed_ms.unwrap_or_default()),
            |(_, _, time)| time,
        );
        self.settled
            .retain(|item| item.session_id != id || item.parent_session_id != parent);
        push_bounded(
            &mut self.settled,
            SubagentRunItemDto {
                session_id: id.to_owned(),
                parent_session_id: parent.to_owned(),
                role,
                task_preview: String::new(),
                status,
                started_at_ms,
                elapsed_ms,
                input_tokens: data["usage"]["inputTokens"].as_u64().unwrap_or_default(),
                output_tokens: data["usage"]["outputTokens"].as_u64().unwrap_or_default(),
                summary: None,
                error: None,
                depth: 1,
            },
        );
    }

    pub(crate) fn rows(&self, parent: &SessionId) -> Vec<SubagentRunItemDto> {
        self.settled
            .iter()
            .filter(|item| item.parent_session_id == parent.as_str())
            .cloned()
            .collect()
    }
}

fn push_bounded<T>(rows: &mut VecDeque<T>, row: T) {
    if rows.len() == MAX_ROWS {
        rows.pop_front();
    }
    rows.push_back(row);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cold_subagent_history_restores_only_settled_metadata_in_the_parent() {
        let mut history = SubagentHistory::default();
        let parent = SessionId::new("parent");
        let other = SessionId::new("other");
        let start = |id| json!({"phase":"start","id":id,"parentSessionId":"parent"});
        history.record(&SessionEvent::new(
            "clat/subagent",
            1,
            110,
            start("finished"),
        ));
        history.record(&SessionEvent::new(
            "clat/subagent",
            2,
            120,
            start("interrupted"),
        ));
        history.record(&SessionEvent::new(
            "clat/subagent",
            3,
            130,
            json!({
                "phase":"end","id":"finished","parentSessionId":"parent","role":"reviewer",
                "elapsedMs":20,"stopReason":"completed","usage":{"inputTokens":3,"outputTokens":5}
            }),
        ));
        let found = history.rows(&parent);
        assert_eq!(found.len(), 1);
        let row = &found[0];
        assert_eq!(row.session_id, "finished");
        assert_eq!(row.started_at_ms, 110);
        assert_eq!(row.status, SubagentRunStatus::Completed);
        assert_eq!((row.input_tokens, row.output_tokens), (3, 5));
        assert!(row.summary.is_none() && row.task_preview.is_empty());
        assert!(history.rows(&other).is_empty());
    }
}
