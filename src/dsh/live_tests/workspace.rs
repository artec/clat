use super::*;
use crate::dsh::{
    backend::DshEvent,
    frames::DshFrame,
    workspace::{Operation, State, apply},
};
use std::sync::mpsc::{Receiver, sync_channel};

pub(super) fn exercise(client: &DshClient, port: u16, cookie: &str, session: &str) {
    let epoch = Arc::new(AtomicU64::new(1));
    let (left_tx, left_rx) = sync_channel(64);
    let (right_tx, right_rx) = sync_channel(64);
    let _left = mux::open(port, cookie, None, left_tx, 1, &epoch).unwrap();
    let _right = mux::open(port, cookie, None, right_tx, 1, &epoch).unwrap();
    let other = DshClient::new(port).with_cookie(cookie).with_typert_era();
    let mut left_state = None;
    let mut right_state = None;
    let flags = |state: &State| {
        (
            state.pinned_session_ids.iter().any(|id| id == session),
            state.archived_session_ids.iter().any(|id| id == session),
        )
    };
    for (operation, endpoint, expected) in [
        (None, None, (false, false)),
        (Some(Operation::Pin), None, (true, false)),
        (None, Some("workspace/unpinSession"), (false, false)),
        (None, Some("workspace/archiveSession"), (false, true)),
        (Some(Operation::Restore), None, (false, false)),
    ] {
        if let Some(operation) = operation {
            operation.execute(client, session).unwrap();
        }
        if let Some(endpoint) = endpoint {
            other
                .call(endpoint, json!({"request": {"sessionId": session}}))
                .unwrap();
        }
        wait_for(&left_rx, &mut left_state, |state| flags(state) == expected);
        wait_for(&right_rx, &mut right_state, |state| {
            flags(state) == expected
        });
    }
    epoch.store(2, std::sync::atomic::Ordering::Release);
}

fn wait_for(
    events: &Receiver<DshEvent>,
    state: &mut Option<State>,
    ready: impl Fn(&State) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while let Ok(event) = events.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        match event {
            DshEvent::Frame {
                frame: DshFrame::Workspace(frame),
                ..
            } => {
                apply(state, frame);
                if state.as_ref().is_some_and(&ready) {
                    return;
                }
            }
            _ => {}
        }
        assert!(
            Instant::now() < deadline,
            "workspace projection did not settle: {state:?}"
        );
    }
    panic!("workspace projection did not settle: {state:?}");
}
