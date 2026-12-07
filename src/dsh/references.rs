use super::client::{DshApiError, DshClient};
use serde::Deserialize;
use serde_json::json;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SessionReference {
    pub(crate) label: String,
    pub(crate) display_title: Option<String>,
    pub(crate) mention: String,
}

impl SessionReference {
    pub(crate) fn title(&self) -> &str {
        self.display_title.as_deref().unwrap_or(&self.label)
    }
}

#[derive(Debug)]
pub(crate) struct Matches {
    pub(crate) files: Result<Vec<String>, DshApiError>,
    pub(crate) sessions: Vec<SessionReference>,
}

pub(crate) fn matches(client: &DshClient, session: &str, query: &str, quoted: bool) -> Matches {
    std::thread::scope(|scope| {
        let session_lookup = (!quoted).then(|| scope.spawn(|| sessions(client, session, query)));
        let files = list(client, session, query);
        let sessions = session_lookup
            .and_then(|worker| worker.join().ok())
            .unwrap_or_default();
        Matches { files, sessions }
    })
}

pub(crate) fn sessions(client: &DshClient, session: &str, query: &str) -> Vec<SessionReference> {
    let Ok(reply) = client.call(
        "sessionReferenceResolver/candidates",
        json!({"agentId": session, "query": query}),
    ) else {
        return Vec::new();
    };
    serde_json::from_value::<Vec<SessionReference>>(reply)
        .unwrap_or_default()
        .into_iter()
        .filter(|row| row.mention.starts_with("@[") && !row.mention.chars().any(char::is_control))
        .collect()
}

#[derive(Deserialize)]
struct Candidate {
    path: String,
    kind: Kind,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    File,
    Directory,
}

pub(crate) fn list(
    client: &DshClient,
    session: &str,
    query: &str,
) -> Result<Vec<String>, DshApiError> {
    let value = client.call(
        "fileReferences/list",
        json!({"agentId": session, "query": query}),
    )?;
    let entries: Vec<Candidate> = serde_json::from_value(value).map_err(|error| DshApiError {
        code: "protocol".into(),
        message: error.to_string(),
    })?;
    Ok(entries
        .into_iter()
        .filter_map(|entry| {
            if entry.path.is_empty() || entry.path.chars().any(|ch| ch.is_control() || ch == '"') {
                return None;
            }
            Some(match entry.kind {
                Kind::File => entry.path,
                Kind::Directory => format!("{}/", entry.path.trim_end_matches('/')),
            })
        })
        .collect())
}
