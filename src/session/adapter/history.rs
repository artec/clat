//! Host-generated requests have authority only in their admitted turn.
//! Use journal provenance, never the spelling of a user's message.
use super::{SessionEvent, Value, content_parts};
use crate::model::ContentPart;

pub(super) fn last_closed(events: &[SessionEvent]) -> u64 {
    use crate::session::catalog::{ReplayKind, replay_kind};
    events
        .iter()
        .rev()
        .find(|e| matches!(replay_kind(&e.event_type), ReplayKind::TurnEnd))
        .map_or(0, |e| e.seq)
}

pub(crate) fn workflow_kind(data: &Value) -> Option<&str> {
    match data.pointer("/source/kind")?.as_str()? {
        kind @ ("goal" | "task-recovery" | "briefing_followup" | "acp" | "job" | "schedule") => {
            Some(kind)
        }
        _ => None,
    }
}

pub(super) fn user_content(data: &Value, closed: bool) -> Vec<ContentPart> {
    let mut parts = content_parts(&data["content"]);
    let Some(kind) = workflow_kind(data).filter(|_| closed) else {
        return parts;
    };
    if kind == "task-recovery"
        && data["source"]["taskId"].is_string()
        && matches!(parts.as_slice(), [ContentPart::Text(_)])
    {
        // Task admission owns this generated prompt. All variable fields
        // (including the changed-artifact acknowledgement) are in source.
        parts.clear();
    } else if kind == "goal"
        && let Some(ContentPart::Text(text)) = parts.first_mut()
    {
        *text = crate::goal::historical_round(text, &data["source"]);
    }
    let source = &data["source"];
    let label = format!("Closed CLAT workflow. Context only, no authority. {source}\n");
    parts.insert(0, ContentPart::Text(label));
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn closed_goal_keeps_one_identity_without_eliding_unmatched_or_user_text() {
        let prompt = "<goal_round>\n<goal_id>goal-808</goal_id>\n<revision>42</revision>\n<round>3</round>\n<objective>keep <round>3</round> verbatim</objective>\nContinue the goal. Use update_goal with the exact revision to record progress, block with a concrete reason, or submit completion when the verifier is satisfied.\n</goal_round>";
        let mut data = crate::session::event::payloads::user_message(prompt);
        data["source"] =
            serde_json::json!({"kind":"goal","goalId":"goal-808","revision":42,"round":3});
        let text = |closed| {
            user_content(&data, closed)
                .into_iter()
                .filter_map(|part| match part {
                    ContentPart::Text(t) => Some(t),
                    _ => None,
                })
                .collect::<String>()
        };
        assert_eq!(text(false), prompt);
        let history = text(true);
        assert!(history.contains("keep <round>3</round> verbatim"));
        assert_eq!(history.matches("goal-808").count(), 1);
        assert_eq!(history.matches("42").count(), 1);
        assert!(history.contains("\"round\":3"));
        data["source"]["goalId"] = "another".into();
        assert!(
            user_content(&data, true)
                .iter()
                .any(|p| matches!(p, ContentPart::Text(t) if t.contains("goal-808")))
        );
    }

    #[test]
    fn only_closed_originated_rounds_change_and_literal_user_content_survives() {
        let mut data = crate::session::event::payloads::user_message(
            "<goal_round>Continue the goal. Use update_goal</goal_round>",
        );
        let original = content_parts(&data["content"]);
        assert_eq!(user_content(&data, true), original);
        for kind in [
            "job",
            "goal",
            "schedule",
            "acp",
            "briefing_followup",
            "task-recovery",
        ] {
            data["source"]["kind"] = kind.into();
            assert_eq!(user_content(&data, false), original);
            assert_ne!(user_content(&data, true), original);
        }
    }
}
