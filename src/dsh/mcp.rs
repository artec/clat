use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    client::{DshApiError, DshClient},
    settings::{self, Operation},
};

mod advanced;
pub(crate) use advanced::Field;

const NAMESPACE: &str = "mcp-manager";

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Frame {
    Roster(Vec<Server>),
    Unavailable,
    Failed,
    Ended,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub(crate) struct Server {
    pub(crate) name: String,
    pub(crate) configured: bool,
    pub(crate) status: Status,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub(crate) enum Status {
    Disabled,
    WaitingCredentials,
    Connecting,
    Connected {
        #[serde(rename = "toolCount")]
        tool_count: usize,
    },
    Reconnecting,
    Failed,
    Closed,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Probe {
    pub(crate) ok: bool,
    pub(crate) close_confirmed: bool,
    pub(crate) cleanup_error: Option<String>,
    #[serde(default)]
    pub(crate) tool_names: Vec<String>,
    #[serde(default)]
    pub(crate) truncated: bool,
    pub(crate) stage: Option<String>,
    #[cfg(test)]
    pub(crate) message: Option<String>,
}

#[derive(Debug)]
pub(crate) struct Config {
    namespace: settings::Namespace,
    writable: bool,
}

impl Config {
    pub(crate) fn writable(&self) -> bool {
        self.writable
    }

    pub(crate) fn contains(&self, name: &str) -> bool {
        self.namespace.value["servers"].get(name).is_some()
    }

    pub(crate) fn endpoint(&self, name: &str) -> Option<Endpoint> {
        let entry = self.namespace.value.get("servers")?.get(name)?;
        match entry.get("transport")?.as_str()? {
            "stdio" => Some(Endpoint::Stdio {
                command: entry.get("command")?.as_str()?.to_owned(),
                args: serde_json::from_value(entry.get("args")?.clone()).ok()?,
            }),
            "streamable-http" => Some(Endpoint::Http {
                url: entry.get("url")?.as_str()?.to_owned(),
            }),
            _ => None,
        }
    }

    pub(crate) fn enabled(&self, name: &str) -> Option<bool> {
        self.namespace
            .value
            .get("servers")?
            .get(name)?
            .get("enabled")?
            .as_bool()
    }

    pub(crate) fn removable(&self, name: &str) -> bool {
        self.writable
            && self.namespace.user["servers"].get(name).is_some()
            && self.namespace.base["servers"].get(name).is_none()
    }

    pub(crate) fn edit(&self, name: String, edit: Edit) -> Option<Action> {
        self.writable.then_some(Action::Edit {
            name,
            revision: self.namespace.revision,
            edit,
        })
    }
}

pub(crate) enum Edit {
    Enabled(bool),
    Add(Endpoint),
    Endpoint { before: Endpoint, after: Endpoint },
    Advanced(Vec<(Vec<String>, Operation)>),
    Remove,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Endpoint {
    Stdio { command: String, args: Vec<String> },
    Http { url: String },
}

impl Endpoint {
    fn changes(self, before: Self) -> Vec<(&'static str, Value)> {
        match (self, before) {
            (Self::Http { url }, Self::Http { url: old }) if url != old => {
                vec![("url", json!(url))]
            }
            (
                Self::Stdio { command, args },
                Self::Stdio {
                    command: old_command,
                    args: old_args,
                },
            ) => [
                (command != old_command).then(|| ("command", json!(command))),
                (args != old_args).then(|| ("args", json!(args))),
            ]
            .into_iter()
            .flatten()
            .collect(),
            _ => Vec::new(),
        }
    }

    fn entry(self) -> Value {
        match self {
            Self::Stdio { command, args } => {
                json!({"transport": "stdio", "command": command, "args": args, "enabled": false})
            }
            Self::Http { url } => {
                json!({"transport": "streamable-http", "url": url, "enabled": false})
            }
        }
    }
}

pub(crate) enum Action {
    Load,
    Credential {
        reference: String,
        value: String,
    },
    Restart(String),
    Probe(String),
    Edit {
        name: String,
        revision: u64,
        edit: Edit,
    },
}

#[derive(Debug)]
pub(crate) enum Reply {
    Loaded(Option<Config>),
    Restarted,
    Probed(Probe),
    Edited(Config),
    CredentialSaved,
}

impl Action {
    pub(crate) fn execute(self, client: &DshClient) -> Result<Reply, DshApiError> {
        match self {
            Self::Load => {
                let settings = settings::describe(client)?;
                Ok(Reply::Loaded(
                    settings
                        .namespaces
                        .into_iter()
                        .find(|ns| ns.ns == NAMESPACE)
                        .map(|namespace| Config {
                            namespace,
                            writable: settings.writable,
                        }),
                ))
            }
            Self::Credential { reference, value } => {
                settings::providers::write_credential(client, &reference, Some(value))?;
                Ok(Reply::CredentialSaved)
            }
            Self::Restart(name) => {
                client.call("mcpManager/restart", json!({"name": name}))?;
                Ok(Reply::Restarted)
            }
            Self::Probe(name) => {
                let value = client.call("mcpManager/probe", json!({"name": name}))?;
                serde_json::from_value(value)
                    .map(Reply::Probed)
                    .map_err(|_| DshApiError {
                        code: "protocol".into(),
                        message: "invalid MCP probe reply".into(),
                    })
            }
            Self::Edit {
                name,
                revision,
                edit,
            } => {
                let changes = edit.path_changes(name);
                if changes.is_empty() {
                    return Err(DshApiError {
                        code: "settings/rejected".into(),
                        message: "no MCP setting changed".into(),
                    });
                }
                let namespace = settings::mutate_fields(client, NAMESPACE, revision, changes)?;
                Ok(Reply::Edited(Config {
                    namespace,
                    writable: true,
                }))
            }
        }
    }
}

impl Edit {
    fn path_changes(self, name: String) -> Vec<(Vec<String>, Operation)> {
        let path = vec!["servers".into(), name];
        match self {
            Self::Enabled(enabled) => {
                let mut path = path;
                path.push("enabled".into());
                vec![(path, Operation::Set(json!(enabled)))]
            }
            Self::Add(endpoint) => vec![(path, Operation::Set(endpoint.entry()))],
            Self::Remove => vec![(path, Operation::Unset)],
            Self::Advanced(changes) => changes,
            Self::Endpoint { before, after } => after
                .changes(before)
                .into_iter()
                .map(|(field, value)| {
                    let mut path = path.clone();
                    path.push(field.into());
                    (path, Operation::Set(value))
                })
                .collect(),
        }
    }
}

pub(crate) fn stream_item(value: Value) -> Frame {
    serde_json::from_value(value).map_or(Frame::Failed, Frame::Roster)
}

pub(crate) fn stream_error(code: Option<&str>) -> Frame {
    match code {
        Some(
            "gateway/invocation-unavailable"
            | "gateway/context-not-found"
            | "gateway/lookup-not-found",
        ) => Frame::Unavailable,
        _ => Frame::Failed,
    }
}

pub(crate) fn valid_name(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}
