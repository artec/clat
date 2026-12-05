//! Transient, Host-wide knowledge of whether a frontend has the user's focus.
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use uuid::Uuid;
use super::protocol::RpcError;
use serde_json::{Value, json};

const FOCUS_LEASE: Duration = Duration::from_secs(18);
const MAX_CLIENTS: usize = 128;

#[derive(Default)]
pub(super) struct FrontendAttention(Mutex<BTreeMap<Uuid, Instant>>);

impl FrontendAttention {
    pub(super) fn dispatch(&self, method: &str, params: &Value) -> Result<Value, RpcError> {
        if method == "host.focus" {
            let client = params["client"]
                .as_str()
                .and_then(|id| Uuid::parse_str(id).ok())
                .ok_or_else(|| RpcError::bad_request("invalid focus client id"))?;
            let foreground = params["foreground"]
                .as_bool()
                .ok_or_else(|| RpcError::bad_request("foreground must be boolean"))?;
            if !self.report(client, foreground) {
                return Err(RpcError::busy("too many foreground clients"));
            }
        }
        Ok(json!({"foreground": self.any_foreground()}))
    }

    pub(super) fn report(&self, id: Uuid, foreground: bool) -> bool {
        self.report_at(id, foreground, Instant::now())
    }

    fn report_at(&self, id: Uuid, foreground: bool, now: Instant) -> bool {
        let mut clients = self.0.lock().expect("frontend attention");
        clients.retain(|_, deadline| *deadline > now);
        if !foreground {
            clients.remove(&id);
        } else if clients.len() < MAX_CLIENTS || clients.contains_key(&id) {
            clients.insert(id, now + FOCUS_LEASE);
        } else {
            return false;
        }
        true
    }

    pub(super) fn any_foreground(&self) -> bool {
        self.any_at(Instant::now())
    }

    fn any_at(&self, now: Instant) -> bool {
        let mut clients = self.0.lock().expect("frontend attention");
        clients.retain(|_, deadline| *deadline > now);
        !clients.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completion_sound_focus_lease_retires_disconnected_frontends() {
        let now = Instant::now();
        let attention = FrontendAttention::default();
        let desktop = Uuid::new_v4();
        let tui = Uuid::new_v4();

        assert!(attention.report_at(desktop, true, now));
        assert!(attention.report_at(tui, false, now));
        assert!(attention.any_at(now + FOCUS_LEASE / 2));
        assert!(!attention.any_at(now + FOCUS_LEASE));
    }
}
