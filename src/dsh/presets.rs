use super::client::{DshApiError, DshClient};
use serde::Deserialize;
use serde_json::json;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preset {
    pub(crate) id: String,
    pub(crate) name: Option<String>,
    pub(crate) description: Option<String>,
    pub(crate) is_default: bool,
    pub(crate) broken: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Roster {
    presets: Vec<Preset>,
}

pub(crate) fn list(client: &DshClient) -> Result<Vec<Preset>, DshApiError> {
    let value = client.call("agentPresets/list", json!({}))?;
    serde_json::from_value::<Roster>(value)
        .map(|roster| roster.presets)
        .map_err(|error| DshApiError {
            code: "protocol".into(),
            message: error.to_string(),
        })
}

pub(crate) fn create(client: &DshClient, cwd: &str, preset: &str) -> Result<String, DshApiError> {
    let mut request = json!({"agentPreset": preset});
    if !cwd.is_empty() {
        request["cwd"] = json!(cwd);
    }
    let created = client.call("session/create", json!({"request": request}))?;
    created["sessionId"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| DshApiError {
            code: "protocol".into(),
            message: "session/create reply lacks sessionId".into(),
        })
}
