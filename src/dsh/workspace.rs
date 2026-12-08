use super::client::{DshApiError, DshClient};
use serde::Deserialize;
use serde_json::json;

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct State {
    pub(crate) archived_session_ids: Vec<String>,
    pub(crate) pinned_session_ids: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(
    tag = "type",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum Frame {
    Baseline {
        value: State,
    },
    Replace {
        value: State,
    },
    Archived {
        archived_session_ids: Vec<String>,
    },
    Pinned {
        pinned_session_ids: Vec<String>,
    },
    #[serde(other)]
    Other,
}

pub(crate) fn apply(state: &mut Option<State>, frame: Frame) {
    match frame {
        Frame::Baseline { value } | Frame::Replace { value } => *state = Some(value),
        Frame::Archived {
            archived_session_ids,
        } => {
            if let Some(state) = state {
                state.archived_session_ids = archived_session_ids;
            }
        }
        Frame::Pinned { pinned_session_ids } => {
            if let Some(state) = state {
                state.pinned_session_ids = pinned_session_ids;
            }
        }
        Frame::Other => {}
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Operation {
    Archive,
    StopAndArchive,
    Restore,
    Pin,
    Unpin,
}

impl Operation {
    pub(crate) fn execute(self, client: &DshClient, session: &str) -> Result<(), DshApiError> {
        let (endpoint, field, expected) = match self {
            Self::Archive | Self::StopAndArchive => {
                ("workspace/archiveSession", "archivedSessionIds", true)
            }
            Self::Restore => ("workspace/unarchiveSession", "archivedSessionIds", false),
            Self::Pin => ("workspace/pinSession", "pinnedSessionIds", true),
            Self::Unpin => ("workspace/unpinSession", "pinnedSessionIds", false),
        };
        let request = if self == Self::StopAndArchive {
            json!({"sessionId": session, "stopActivity": true})
        } else {
            json!({"sessionId": session})
        };
        let reply = client.call(endpoint, json!({"request": request}))?;
        if reply[field]
            .as_array()
            .is_some_and(|ids| ids.iter().any(|id| id.as_str() == Some(session)) == expected)
        {
            Ok(())
        } else {
            Err(DshApiError {
                code: "protocol".into(),
                message: format!("invalid {endpoint} receipt"),
            })
        }
    }
}
