use super::client::{DshApiError, DshClient};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Wait {
    pub(crate) call_id: String,
    #[serde(default)]
    pub(crate) timed: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Continued {
    pub(crate) call_id: String,
    pub(crate) questions: Vec<Value>,
}

pub(crate) fn continued(projection: Option<&Value>) -> Vec<Continued> {
    projection
        .and_then(|value| value["active"].as_array())
        .into_iter()
        .flatten()
        .filter(|entry| entry["state"] == "continued")
        .filter_map(|entry| serde_json::from_value::<Continued>(entry.clone()).ok())
        .filter(|entry| !entry.call_id.is_empty() && !entry.questions.is_empty())
        .collect()
}

pub(crate) fn reply_is_queued(inbox: Option<&Value>, call_id: &str) -> bool {
    ["next-step", "next-turn"].into_iter().any(|key| {
        inbox
            .and_then(|value| value[key].as_array())
            .into_iter()
            .flatten()
            .any(|item| {
                item["source"]["kind"] == "user-question-reply"
                    && item["source"]["callId"] == call_id
            })
    })
}

#[derive(Clone, Debug)]
pub(crate) struct ReplyTarget {
    pub(crate) session: String,
    pub(crate) generation: u64,
    pub(crate) call_id: String,
    pub(crate) request: uuid::Uuid,
}

pub(crate) fn answer(
    client: &DshClient,
    target: &ReplyTarget,
    answers: &[Value],
) -> Result<bool, DshApiError> {
    let value = client.call(
        "userQuestions/answer",
        json!({
            "agentId": target.session,
            "callId": target.call_id,
            "answer": {"answers": answers}
        }),
    )?;
    value.as_bool().ok_or_else(|| DshApiError {
        code: "protocol".into(),
        message: "userQuestions/answer did not return a boolean".into(),
    })
}
