use super::client::{DshApiError, DshClient};
use serde::Deserialize;
use serde_json::json;

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub(crate) struct State {
    pub(crate) status: String,
    pub(crate) attempt: Option<Attempt>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Attempt {
    pub(crate) id: String,
    pub(crate) phase: String,
    pub(crate) authorize_url: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Wallet {
    pub(crate) currency: String,
    pub(crate) balance: String,
}

#[derive(Debug, Deserialize)]
#[serde(
    tag = "status",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum Balance {
    Ready {
        value: Vec<Wallet>,
        bonus_wallets: Vec<Wallet>,
    },
    Failed,
}

#[derive(Debug)]
pub(crate) enum Action {
    Refresh,
    SignIn { port: u16 },
    Cancel { id: String },
    SignOut,
}

#[derive(Debug)]
pub(crate) struct Reply {
    pub(crate) state: State,
    pub(crate) balance: Option<Balance>,
}

impl Action {
    pub(crate) fn execute(self, client: &DshClient, locale: &str) -> Result<Reply, DshApiError> {
        let metadata = json!({
            "version": env!("CARGO_PKG_VERSION"), "locale": locale,
            "timezoneOffsetSeconds": jiff::Zoned::now().offset().seconds(),
        });
        let state: State = decode(match self {
            Self::Refresh => client.call("account/getState", json!({})),
            Self::SignIn { port } => client.call("account/startSignIn", json!({
                "client": metadata, "callbackOrigin": format!("http://127.0.0.1:{port}"), "loginSource": "web",
            })),
            Self::Cancel { id } => client.call("account/cancelSignIn", json!({"attemptId": id})),
            Self::SignOut => {
                if client.call("account/hasRunningAccountTasks", json!({}))? == true {
                    return Err(DshApiError { code: "account-tasks-running".into(), message: "the account is in use by a running task".into() });
                }
                client.call("account/signOut", json!({"client": metadata}))
            }
        }?)?;
        let balance = if state.status == "credential-stored" {
            decode(client.call("account/getBalance", json!({"client": metadata}))?)
                .ok()
                .flatten()
        } else {
            None
        };
        Ok(Reply { state, balance })
    }
}

fn decode<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> Result<T, DshApiError> {
    serde_json::from_value(value).map_err(|error| DshApiError {
        code: "protocol".into(),
        message: error.to_string(),
    })
}
