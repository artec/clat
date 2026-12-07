use super::*;
use crate::dsh::client::DshApiError;
use std::sync::atomic::AtomicBool;

/// Dropping the active selection prevents a queued thread from sending a stale
/// stop. The native endpoint accepts a session id, with no turn precondition.
pub(super) struct Ticket {
    id: uuid::Uuid,
    active: Arc<AtomicBool>,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
    }
}

impl App {
    pub(in crate::tui) fn cancel_dsh(&mut self) {
        if !self.running || self.cancel_requested {
            return;
        }
        let Some(dsh) = self.dsh.as_mut().filter(|dsh| dsh.connected) else {
            self.flash_message(UiMessage::new("tui.dsh_connecting"));
            return;
        };
        let Some(session) = dsh.current_session().map(str::to_owned) else {
            return;
        };
        let request = uuid::Uuid::new_v4();
        let active = Arc::new(AtomicBool::new(true));
        let generation = dsh.generation;
        let client = dsh.client.clone();
        let events = dsh.events.clone();
        dsh.stop_request = Some(Ticket {
            id: request,
            active: Arc::clone(&active),
        });
        self.cancel_requested = true;

        // Stop takes its own bounded HTTP call so uploads/history reads cannot
        // delay it until another turn has already started.
        if let Err(error) = std::thread::Builder::new()
            .name("clat-dsh-cancel".into())
            .spawn(move || {
                if active.load(Ordering::Acquire) {
                    let result = backend::cancel_session(&client, &session);
                    let _ = events.send(DshEvent::Reply(TaskReply::Cancelled {
                        session,
                        generation,
                        request,
                        result,
                    }));
                }
            })
        {
            if let Some(dsh) = &mut self.dsh {
                dsh.stop_request = None;
            }
            self.cancel_requested = false;
            self.flash_message(
                UiMessage::new("tui.message_cancel_request_failed_value")
                    .arg("error", error.to_string()),
            );
            return;
        }
        self.flash_message(UiMessage::new("tui.cancelling_progress"));
    }

    pub(super) fn dsh_cancel_reply(
        &mut self,
        session: &str,
        generation: u64,
        request: uuid::Uuid,
        result: Result<(), DshApiError>,
    ) {
        let Some(dsh) = self.dsh.as_mut().filter(|dsh| {
            dsh.connected
                && dsh.generation == generation
                && dsh.current_session() == Some(session)
                && dsh
                    .stop_request
                    .as_ref()
                    .is_some_and(|ticket| ticket.id == request)
        }) else {
            return;
        };
        dsh.stop_request = None;
        if let Err(error) = result {
            self.cancel_requested = false;
            if matches!(error.code.as_str(), "transport" | "protocol")
                || error.code.starts_with("http-")
            {
                self.flash_message(UiMessage::new("tui.dsh_cancel_unconfirmed"));
            } else {
                self.flash_message(
                    UiMessage::new("tui.message_cancel_request_failed_value")
                        .arg("error", error.to_string()),
                );
            }
        }
    }
}

#[cfg(all(test, feature = "runtime-tests"))]
impl Ticket {
    pub(super) fn fixture(id: uuid::Uuid) -> Self {
        Self {
            id,
            active: Arc::new(AtomicBool::new(true)),
        }
    }
}
