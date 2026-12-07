use super::client::{DshApiError, DshClient};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Child {
    pub(crate) id: String,
    pub(crate) label: Option<String>,
    pub(crate) mode: String,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Action {
    History,
    Interrupt,
}

#[derive(Debug)]
pub(crate) enum Reply {
    History(String),
    Interrupted,
}

pub(crate) fn catalog(value: Option<&Value>) -> Vec<Child> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|value| serde_json::from_value(value.clone()).ok())
        .collect()
}

impl Action {
    pub(crate) fn execute(
        self,
        client: &DshClient,
        parent: &str,
        child: &Child,
    ) -> Result<Reply, DshApiError> {
        match self {
            Self::History => history(client, parent, child).map(Reply::History),
            Self::Interrupt => {
                let result = client.call(
                    "subagents/interruptByUser",
                    json!({"childSessionId": child.id}),
                )?;
                if result["accepted"] == true {
                    Ok(Reply::Interrupted)
                } else {
                    Err(DshApiError {
                        code: "protocol".into(),
                        message: "the Host did not acknowledge the subagent interrupt".into(),
                    })
                }
            }
        }
    }
}

fn history(client: &DshClient, parent: &str, child: &Child) -> Result<String, DshApiError> {
    let reply = client.call("session/events", json!({"request": {
        "address": {"kind": "subagent", "parentSessionId": parent, "childSessionId": child.id, "mode": child.mode},
        "maxMessages": 30
    }}))?;
    let records = reply["records"].as_array().ok_or_else(|| DshApiError {
        code: "protocol".into(),
        message: "subagent history lacks records".into(),
    })?;
    let mut messages = records
        .iter()
        .filter_map(|entry| {
            let event = &entry["event"];
            if !matches!(
                event["type"].as_str(),
                Some("user/message" | "assistant/message")
            ) {
                return None;
            }
            let text = event
                .pointer("/data/content")?
                .as_array()?
                .iter()
                .filter(|block| block["type"] == "text")
                .filter_map(|block| block["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            Some((event["seq"].as_u64()?, text))
        })
        .collect::<Vec<_>>();
    messages.sort_unstable_by_key(|(seq, _)| *seq);
    Ok(messages
        .into_iter()
        .map(|(_, text)| text)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n"))
}
