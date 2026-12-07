use serde::Deserialize;
use serde_json::{Value, json};

use super::client::{DshApiError, DshClient};

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Job {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) owner: Option<String>,
    pub(crate) status: Status,
    pub(crate) progress: Option<String>,
    pub(crate) detail: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Status {
    Running,
    Stopping,
    Completed,
    Killed,
    Failed,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Chunk {
    pub(crate) at: u64,
    pub(crate) text: String,
    #[serde(default)]
    pub(crate) gap_before: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub(crate) enum Item {
    Rows {
        jobs: Vec<Job>,
    },
    Opened {
        job: Job,
        from: u64,
    },
    Output {
        chunks: Vec<Chunk>,
        next: u64,
        #[serde(default)]
        lossy: bool,
    },
    Status {
        job: Job,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Frame {
    Item(Item),
    Unavailable,
    Failed,
    Ended,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum KillOutcome {
    Requested,
    AlreadyFinished,
}

#[derive(Deserialize)]
struct KillReceipt {
    outcome: KillOutcome,
}

pub(crate) fn kill(
    client: &DshClient,
    session: &str,
    job: &str,
) -> Result<KillOutcome, DshApiError> {
    let value = client.call(
        "job/kill",
        json!({"request": {"sessionId": session, "jobId": job}}),
    )?;
    serde_json::from_value::<KillReceipt>(value)
        .map(|receipt| receipt.outcome)
        .map_err(|_| DshApiError {
            code: "protocol".into(),
            message: "invalid job kill receipt".into(),
        })
}

pub(crate) enum Stream<'a> {
    Rows {
        session: &'a str,
    },
    Output {
        owner: Option<&'a str>,
        job: &'a str,
    },
}

impl Stream<'_> {
    pub(super) fn open(&self) -> (&'static str, Value) {
        match self {
            Self::Rows { session } => (
                "job/list",
                json!({"args": {"request": {"sessionId": session}}}),
            ),
            Self::Output { owner, job } => {
                let mut request = json!({"jobId": job});
                if let Some(owner) = owner {
                    request["sessionId"] = json!(owner);
                }
                ("job/follow", json!({"args": {"request": request}}))
            }
        }
    }
}

pub(super) fn translate(kind: &str, value: &Value) -> Frame {
    match kind {
        "item" => serde_json::from_value(value["value"].clone()).map_or(Frame::Failed, Frame::Item),
        "error"
            if value.pointer("/error/code").and_then(Value::as_str)
                == Some("gateway/invocation-unavailable") =>
        {
            Frame::Unavailable
        }
        "end" => Frame::Ended,
        _ => Frame::Failed,
    }
}

const RETAINED_BYTES: usize = 96 * 1024;

#[derive(Default)]
pub(crate) struct Output {
    pub(crate) text: String,
    pub(crate) truncated: bool,
    next: Option<u64>,
}

impl Output {
    pub(crate) fn anchor(&mut self, from: u64) {
        self.text.clear();
        self.truncated = from != 0;
        self.next = Some(from);
    }

    pub(crate) fn update(&mut self, chunks: Vec<Chunk>, next: u64, lossy: bool) -> bool {
        let Some(previous) = self.next else {
            return false;
        };
        if next < previous {
            return false;
        }
        let mut cursor = previous;
        for chunk in &chunks {
            if chunk.at < cursor {
                return false;
            }
            cursor = chunk.at.saturating_add(chunk.text.len() as u64);
        }
        if cursor > next {
            return false;
        }
        if lossy {
            self.text.clear();
            self.truncated = true;
        }
        let mut append_at = previous;
        for chunk in chunks {
            if chunk.gap_before || chunk.at > append_at {
                self.text.clear();
                self.truncated = true;
            }
            append_at = chunk.at + chunk.text.len() as u64;
            self.text.push_str(&chunk.text);
        }
        if self.text.len() > RETAINED_BYTES {
            let mut start = self.text.len() - RETAINED_BYTES;
            while !self.text.is_char_boundary(start) {
                start += 1;
            }
            self.text.drain(..start);
            self.truncated = true;
        }
        self.next = Some(next);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_output_marks_an_internal_gap_and_keeps_all_later_text() {
        let mut output = Output::default();
        output.anchor(0);
        let chunks = vec![
            Chunk {
                at: 0,
                text: "first".into(),
                gap_before: false,
            },
            Chunk {
                at: 9,
                text: "last".into(),
                gap_before: false,
            },
        ];
        assert!(output.update(chunks, 13, false));
        assert!(output.truncated);
        assert_eq!(output.text, "last");
    }

    #[test]
    fn job_output_rejects_replay_and_marks_the_retained_suffix() {
        let mut output = Output::default();
        output.anchor(0);
        let chunk = |at, text: &str, gap_before| Chunk {
            at,
            text: text.into(),
            gap_before,
        };
        assert!(output.update(vec![chunk(0, "旧", false)], 3, false));
        assert!(!output.update(vec![chunk(0, "旧", false)], 3, false));
        assert!(output.update(vec![chunk(9, "新", true)], 12, true));
        assert_eq!(output.text, "新");
        assert!(output.truncated);
    }
}
