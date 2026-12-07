use super::client::{DshApiError, DshClient};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub(crate) struct Summary {
    pub(crate) files: Vec<File>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct File {
    pub(crate) display: String,
    pub(crate) added: u64,
    pub(crate) deleted: u64,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Query {
    Summary { seq: u64 },
    Diff { seq: u64, index: usize },
}

#[derive(Debug)]
pub(crate) enum Reply {
    Summary(Summary),
    Diff(String),
    Binary,
    Oversized,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Diff {
    Text { hunks: Vec<Hunk> },
    Binary,
    Oversized,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Hunk {
    old_start: u64,
    old_lines: u64,
    new_start: u64,
    new_lines: u64,
    lines: Vec<String>,
}

impl Query {
    pub(crate) fn execute(self, client: &DshClient, session: &str) -> Result<Reply, DshApiError> {
        match self {
            Self::Summary { seq } => client
                .get_json(
                    "changes.summary",
                    &[("sessionId", session), ("seq", &seq.to_string())],
                )
                .map(Reply::Summary),
            Self::Diff { seq, index } => {
                let diff = client.get_json(
                    "changes.diff",
                    &[
                        ("sessionId", session),
                        ("seq", &seq.to_string()),
                        ("index", &index.to_string()),
                    ],
                )?;
                Ok(match diff {
                    Diff::Text { hunks } => Reply::Diff(unified(hunks)),
                    Diff::Binary => Reply::Binary,
                    Diff::Oversized => Reply::Oversized,
                })
            }
        }
    }
}

fn unified(hunks: Vec<Hunk>) -> String {
    use std::fmt::Write as _;
    let mut text = String::new();
    for hunk in hunks {
        let _ = writeln!(
            text,
            "@@ -{},{} +{},{} @@",
            hunk.old_start, hunk.old_lines, hunk.new_start, hunk.new_lines
        );
        for line in hunk.lines {
            text.push_str(&line);
            text.push('\n');
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structured_hunks_preserve_line_positions_and_text() {
        let decoded: Diff = serde_json::from_value(serde_json::json!({
            "kind":"text", "hunks":[{
                "oldStart": 9, "oldLines": 2, "newStart": 10, "newLines": 2,
                "lines":[" same text", "-旧行", "+新行"]
            }]
        }))
        .unwrap();
        let Diff::Text { hunks } = decoded else {
            panic!("text comparison")
        };
        assert_eq!(
            unified(hunks),
            "@@ -9,2 +10,2 @@\n same text\n-旧行\n+新行\n"
        );
    }
}
