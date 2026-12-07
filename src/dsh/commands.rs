use super::client::{DshApiError, DshClient};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Debug, Deserialize)]
pub(crate) struct Command {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) input: Option<CommandInput>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CommandInput {
    pub(crate) hint: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Skill {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) path: Option<String>,
    pub(crate) model_invocable: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct SkillPreview {
    pub(crate) text: String,
    pub(crate) eof: bool,
}

pub(crate) fn preview_skill(
    client: &DshClient,
    session: &str,
    name: &str,
) -> Result<SkillPreview, DshApiError> {
    let path = read_skills(client, session)?
        .into_iter()
        .find(|row| row.name == name)
        .and_then(|row| row.path)
        .ok_or_else(|| DshApiError {
            code: "skill-preview-unavailable".into(),
            message: "the DSH skill no longer advertises a file".into(),
        })?;
    decode(client.call(
        "workspaceFiles/read",
        json!({
            "workspaceFileScopeId": session,
            "path": path,
            "range": {"offset": 1},
        }),
    )?)
}

#[derive(Debug, Deserialize)]
struct SkillCatalog {
    skills: Vec<Skill>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct PermissionChoice {
    pub(crate) value: String,
    pub(crate) name: String,
    pub(crate) description: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct PermissionCatalog {
    pub(crate) options: Vec<PermissionChoice>,
}

impl PermissionCatalog {
    pub(crate) fn read(client: &DshClient) -> Result<Self, DshApiError> {
        decode(client.call("permissionPresets/catalog", json!({}))?)
    }
}

#[derive(Debug)]
pub(crate) struct Catalog {
    pub(crate) commands: Vec<Command>,
    pub(crate) skills: Result<Vec<Skill>, DshApiError>,
}

impl Catalog {
    pub(crate) fn read(client: &DshClient, session: &str) -> Result<Self, DshApiError> {
        let commands = decode(client.call("commands/list", json!({"agentId": session}))?)?;
        Ok(Self {
            commands,
            skills: read_skills(client, session),
        })
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct CommandExecution {
    #[serde(rename = "commandId")]
    command_id: String,
    pub(crate) result: CommandOutcome,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(crate) enum CommandOutcome {
    Success { text: Option<String> },
    Error { text: String },
}

#[derive(Debug)]
pub(crate) enum Submission {
    Executed(CommandExecution),
    SkillAccepted,
    Unknown,
}

pub(crate) fn submit(
    client: &DshClient,
    session: &str,
    line: &str,
    allow_skill: bool,
) -> Result<Submission, DshApiError> {
    let reply = client.call(
        "commands/execute",
        json!({
            "agentId": session,
            "line": line,
            "submittedAttachments": [],
        }),
    )?;
    if !reply.is_null() {
        let execution: CommandExecution = decode(reply)?;
        if execution.command_id.is_empty() {
            return Err(DshApiError {
                code: "protocol".into(),
                message: "DSH command receipt has an empty identity".into(),
            });
        }
        return Ok(Submission::Executed(execution));
    }
    let Some(name) = allow_skill
        .then(|| line.split_whitespace().next())
        .flatten()
        .and_then(|head| head.strip_prefix('/'))
    else {
        return Ok(Submission::Unknown);
    };
    if !read_skills(client, session)?
        .iter()
        .any(|skill| skill.name == name)
    {
        return Ok(Submission::Unknown);
    }
    let request = super::backend::prompt_payload(client.era, session, false, line);
    let reply = client.call("session/prompt", json!({"request": request}))?;
    if reply["accepted"] == true {
        Ok(Submission::SkillAccepted)
    } else {
        Err(DshApiError {
            code: "protocol".into(),
            message: "DSH did not acknowledge the skill prompt".into(),
        })
    }
}

fn read_skills(client: &DshClient, session: &str) -> Result<Vec<Skill>, DshApiError> {
    let value = client.call("skills/list", json!({"request": {"sessionId": session}}))?;
    decode::<SkillCatalog>(value).map(|result| result.skills)
}

fn decode<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, DshApiError> {
    serde_json::from_value(value).map_err(|error| DshApiError {
        code: "protocol".into(),
        message: error.to_string(),
    })
}
