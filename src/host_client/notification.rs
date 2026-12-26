//! Owner-authenticated, transient notification projections; never journal facts.
use super::HostClient;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HostNotification {
    pub id: String,
    pub kind: String,
    pub workspace_id: String,
    pub project_root: std::path::PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_id: Option<String>,
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion: Option<NotificationCompletion>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sound_suppressed: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NotificationCompletion {
    pub outcome: NotificationOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationOutcome {
    Succeeded,
    Failed,
    Stopped,
    Interrupted,
    #[serde(other)]
    Unknown,
}

impl HostClient {
    pub fn notification_events(&self) -> Result<super::HostEvents, String> {
        self.notification_stream("/api/notifications")
    }

    pub fn session_notification_events(&self) -> Result<super::HostEvents, String> {
        self.notification_stream("/api/notifications/session-routes-v1")
    }

    fn notification_stream(&self, path: &str) -> Result<super::HostEvents, String> {
        let mut root = self.clone();
        root.prefix.clear();
        super::transport::request(&root, "GET", path, &[]).map(super::HostEvents::new)
    }

    pub fn focus_notification(&self, notification: &HostNotification) -> Result<Self, String> {
        if let Some(route) = &notification.route_id {
            let client = self
                .with_project_route(&notification.workspace_id)?
                .with_session_route(route)?;
            let info = client.call("session.info", &serde_json::json!({}))?;
            if notification.session_id.is_none()
                || info["session_id"].as_str() != notification.session_id.as_deref()
            {
                return Err("inactive notification session".into());
            }
            return Ok(client);
        }
        let client = self.open_project(&notification.project_root, false)?;
        if let Some(id) = &notification.session_id {
            client.focus_session(id)?;
        }
        Ok(client)
    }
}
