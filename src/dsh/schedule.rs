use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::client::{DshApiError, DshClient};

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Entry {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) prompt: String,
    pub(crate) scheduled_at: String,
    pub(crate) updated_at: Option<String>,
    pub(crate) status: Status,
    pub(crate) target: Target,
    #[serde(flatten)]
    rule: StoredRule,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Status {
    Active,
    Paused,
    Ended,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind")]
pub(crate) enum Target {
    #[serde(rename = "session")]
    Session {
        #[serde(rename = "sessionId")]
        session_id: String,
    },
    #[serde(rename = "new_once")]
    NewOnce {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        create: Option<Destination>,
    },
    #[serde(rename = "new")]
    New {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        create: Option<Destination>,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Destination {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) agent_preset: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum StoredRule {
    After {
        #[serde(rename = "afterSeconds")]
        after_seconds: u64,
    },
    At,
    Every {
        #[serde(rename = "everySeconds")]
        every_seconds: u64,
    },
    Daily {
        time: String,
        #[serde(rename = "timeZone")]
        time_zone: String,
    },
    Weekly {
        time: String,
        weekdays: Vec<u8>,
        #[serde(rename = "timeZone")]
        time_zone: String,
    },
    Cron {
        expression: String,
        #[serde(rename = "timeZone")]
        time_zone: String,
    },
    Rrule {
        rrule: String,
    },
    #[serde(other)]
    Unknown,
}

impl Entry {
    pub(crate) fn timing_text(&self) -> Option<String> {
        match &self.rule {
            StoredRule::After { after_seconds } => Some(format!("after {after_seconds}")),
            StoredRule::At => Some(format!("at {}", self.scheduled_at)),
            StoredRule::Every { every_seconds } => Some(format!("every {every_seconds}")),
            StoredRule::Daily { time, time_zone } => Some(format!("daily {time} {time_zone}")),
            StoredRule::Weekly {
                time,
                time_zone,
                weekdays,
            } => Some(format!(
                "weekly {time} {time_zone} {}",
                weekdays
                    .iter()
                    .map(u8::to_string)
                    .collect::<Vec<_>>()
                    .join(",")
            )),
            StoredRule::Cron {
                expression,
                time_zone,
            } => Some(format!("cron {time_zone} {expression}")),
            StoredRule::Rrule { rrule } => Some(format!("rrule {rrule}")),
            StoredRule::Unknown => None,
        }
    }

    pub(crate) fn recurring(&self) -> bool {
        matches!(
            self.rule,
            StoredRule::Every { .. }
                | StoredRule::Daily { .. }
                | StoredRule::Weekly { .. }
                | StoredRule::Cron { .. }
                | StoredRule::Rrule { .. }
        )
    }
}

pub(crate) fn timing(input: &str) -> Option<Value> {
    let (kind, args) = input.trim().split_once(char::is_whitespace)?;
    let args = args.trim();
    if args.is_empty() {
        return None;
    }
    match kind {
        "after" | "every" => interval(kind, args),
        "at" => Some(json!({"kind": "at", "at": args})),
        "daily" | "weekly" => calendar(kind, args),
        "cron" => {
            let (zone, expression) = args.split_once(char::is_whitespace)?;
            Some(
                json!({"kind": "cron", "cron": {"expression": expression.trim(), "time_zone": zone}}),
            )
        }
        "rrule" => Some(json!({"kind": "rrule", "rrule": args})),
        _ => None,
    }
}

fn interval(kind: &str, args: &str) -> Option<Value> {
    let seconds = args
        .parse::<u64>()
        .ok()
        .filter(|seconds| *seconds > 0 && *seconds <= 9_007_199_254_740_991)?;
    match kind {
        "after" => Some(json!({"kind": "after", "after_seconds": seconds})),
        _ if seconds >= 60 => Some(json!({"kind": "every", "every_seconds": seconds})),
        _ => None,
    }
}

fn calendar(kind: &str, args: &str) -> Option<Value> {
    let parts = args.split_whitespace().collect::<Vec<_>>();
    match (kind, parts.as_slice()) {
        ("daily", [time, zone]) => {
            Some(json!({"kind": "daily", "daily": {"time": time, "time_zone": zone}}))
        }
        ("weekly", [time, zone, weekdays]) => {
            let days = weekdays
                .split(',')
                .map(str::parse::<u8>)
                .collect::<Result<Vec<_>, _>>()
                .ok()?;
            Some(
                json!({"kind": "weekly", "weekly": {"time": time, "time_zone": zone, "weekdays": days}}),
            )
        }
        _ => None,
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct History {
    pub(crate) id: String,
    pub(crate) records: Vec<Delivery>,
    pub(crate) next_before: Option<String>,
    pub(crate) earlier_records_unavailable: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Delivery {
    pub(crate) delivered_at: String,
    pub(crate) target_session_id: String,
}

pub(crate) enum Action {
    List,
    History {
        id: String,
        before: Option<String>,
    },
    Create {
        title: String,
        prompt: String,
        timing: Value,
        target: Target,
    },
    Update {
        id: String,
        revision: Option<String>,
        patch: Value,
    },
    Remove {
        id: String,
        revision: Option<String>,
    },
    Run {
        id: String,
        revision: Option<String>,
    },
}

#[derive(Debug)]
pub(crate) enum Reply {
    List(Vec<Entry>),
    History(History),
    Saved(Entry),
    Removed(String),
    Delivered(Entry),
}

impl Action {
    pub(crate) fn execute(self, client: &DshClient) -> Result<Reply, DshApiError> {
        match self {
            Self::List => decode(client.call("schedule/catalog", json!({}))?).map(Reply::List),
            Self::History { id, before } => {
                let mut request = json!({"id": id, "limit": 20});
                if let Some(before) = before { request["before"] = json!(before); }
                decode(request_to(client, "schedule/history", request)?).map(Reply::History)
            }
            Self::Create { title, prompt, timing, target } =>
                decode(request_to(client, "schedule/create", json!({"title": title, "prompt": prompt, "timing": timing, "target": target}))?).map(Reply::Saved),
            Self::Update { id, revision, patch } =>
                decode(request_to(client, "schedule/edit", json!({"id": id, "action": "update", "expectedUpdatedAt": revision, "patch": patch}))?).map(Reply::Saved),
            Self::Remove { id, revision } => {
                let result = request_to(client, "schedule/edit", json!({"id": id, "action": "delete", "expectedUpdatedAt": revision}))?;
                if result["deleted"] == true {
                    Ok(Reply::Removed(id))
                } else {
                    Err(failure("protocol"))
                }
            }
            Self::Run { id, revision } => {
                let current: Entry = decode(request_to(client, "schedule/view", json!({"id": id}))?)?;
                if current.updated_at != revision { return Err(failure("schedule_conflict")); }
                decode(request_to(client, "schedule/run", json!({"id": id}))?).map(Reply::Delivered)
            }
        }
    }
}

fn request_to(client: &DshClient, method: &str, request: Value) -> Result<Value, DshApiError> {
    let value = client.call(method, json!({"request": request}))?;
    if let Some(code) = value["code"].as_str() {
        return Err(failure(code));
    }
    Ok(value)
}

fn decode<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, DshApiError> {
    serde_json::from_value(value).map_err(|_| failure("protocol"))
}

fn failure(code: &str) -> DshApiError {
    DshApiError {
        code: code.into(),
        message: "DSH schedule refused the request or returned an invalid reply".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recurrence_rules_use_native_schedule_shapes() {
        assert_eq!(timing("every 59"), None);
        assert_eq!(
            timing("weekly 08:00:00 Asia/Shanghai 1,3"),
            Some(json!({
                "kind": "weekly", "weekly": {"time": "08:00:00", "time_zone": "Asia/Shanghai", "weekdays": [1,3]}
            }))
        );
        assert_eq!(
            timing("cron UTC 0 8 * * 1-5"),
            Some(json!({
                "kind": "cron", "cron": {"time_zone": "UTC", "expression": "0 8 * * 1-5"}
            }))
        );
    }
}
