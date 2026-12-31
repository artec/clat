//! CLAT owns the top-level feedback key. A tool's original payload stays intact
//! under result if it happens to use the same key, including JSON encoded as text.
use super::EvidenceDecision;
use serde_json::{Value, json};

const FIELD: &str = "clat_runtime_feedback";

#[derive(Clone, Copy)]
pub(super) enum Origin {
    Observation,
    Execution,
    Error,
    Preparation,
    Denial,
}

impl Origin {
    fn correction(self) -> (&'static str, &'static str) {
        match self {
            Self::Denial => (
                "REPEATED_DENIAL",
                "This action was denied and did not run. Do not retry it or use another tool to bypass the restriction. Report the blocker.",
            ),
            Self::Preparation => (
                "REPEATED_PREPARATION_FAILURE",
                "The action did not start. Correct the specific preparation error only if the original request still requires it and permits the correction.",
            ),
            Self::Error => (
                "REPEATED_TOOL_ERROR",
                "The same call returned the same error. Do not assume it had no effect. Stop repeating it and report the blocker unless conditions change within the requested scope.",
            ),
            Self::Execution => (
                "REPEATED_COMMAND_RESULT",
                "The command returned the same observed result. This does not rule out side effects. Do not repeat it on this basis. Report the direct result for a single operation.",
            ),
            Self::Observation => (
                "NO_NEW_EVIDENCE",
                "This observation adds no new evidence. Use the available results or report the blocker. Seek additional evidence only if necessary for the current request.",
            ),
        }
    }
}

fn reserved_key(value: &Value) -> bool {
    match value {
        Value::String(text)
            if text.trim_start().starts_with('{')
                && (text.contains(FIELD) || text.contains("\\u")) =>
        {
            serde_json::from_str::<Value>(text).is_ok_and(|v| v.get(FIELD).is_some())
        }
        _ => value.get(FIELD).is_some(),
    }
}

pub(super) fn annotate(mut output: Value, decision: &EvidenceDecision, origin: Origin) -> Value {
    if reserved_key(&output) {
        output = json!({"result":output});
    }
    if matches!(origin, Origin::Preparation | Origin::Denial) {
        if !output.is_object() {
            output = json!({"result":output});
        }
        output["executed"] = Value::Bool(false);
    }
    let (code, message) = match decision {
        EvidenceDecision::Correct => origin.correction(),
        EvidenceDecision::Advise => (
            "REVIEW_SHELL_PROBES",
            "Use the shell evidence already collected. Stop if it answers the request. Only inspect a specific missing fact when the requested outcome requires it.",
        ),
        EvidenceDecision::Quiet => (
            "QUIET_COMMAND_POLL",
            "This command is still running and the poll returned no new output. Wait on this session if the requested result is still pending. Otherwise report the known state. Do not start another copy.",
        ),
        _ => return output,
    };
    let hint = json!({"code":code,"message":message});
    if let Some(object) = output.as_object_mut() {
        object.insert(FIELD.into(), hint);
        output
    } else {
        json!({"result":output,"clat_runtime_feedback":hint})
    }
}
