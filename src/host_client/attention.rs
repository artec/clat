//! Publish native frontend focus to the shared Host without blocking UI input.
use super::HostClient;
use serde_json::json;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::Duration;

const RENEW_EVERY: Duration = Duration::from_secs(4);

pub struct FocusReporter {
    sender: mpsc::Sender<bool>,
}

impl FocusReporter {
    pub fn start(client: HostClient, foreground: bool) -> Self {
        let (sender, updates) = mpsc::channel();
        std::thread::spawn(move || report_focus(client, updates, foreground));
        Self { sender }
    }

    pub fn set(&self, foreground: bool) {
        let _ = self.sender.send(foreground);
    }
}

fn report_focus(mut client: HostClient, updates: Receiver<bool>, mut foreground: bool) {
    client.prefix.clear();
    let id = uuid::Uuid::new_v4().to_string();
    let send = |focused| {
        let _ = client.call("host.focus", &json!({"client":id,"foreground":focused}));
    };
    if foreground {
        send(true);
    }
    loop {
        let change = if foreground {
            updates.recv_timeout(RENEW_EVERY)
        } else {
            updates.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        match change {
            Ok(value) => {
                let latest = updates.try_iter().last().unwrap_or(value);
                if latest != foreground {
                    foreground = latest;
                    send(foreground);
                }
            }
            Err(RecvTimeoutError::Timeout) if foreground => send(true),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                if foreground {
                    send(false);
                }
                return;
            }
        }
    }
}
