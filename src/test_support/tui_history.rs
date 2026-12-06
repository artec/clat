use std::path::Path;

use crate::session::event::{SessionEvent, TurnEndReason, payloads};
use crate::session::header::SessionHeader;
use crate::session::id::SessionId;
use crate::session::key::{ProjectKey, SessionKey};
use crate::session::persistence::{JsonlBackend, JsonlCompression};

/// Write a deterministic transcript through the real journal backend without
/// running thousands of individual model requests during benchmark setup.
pub fn seed_tui_history(
    application: &mut crate::TrustedProjectApplication,
    root: &Path,
    project: &Path,
    rounds: usize,
) {
    let cwd = project.canonicalize().expect("fixture project cwd");
    let cwd = cwd.to_str().expect("UTF-8 fixture project cwd");
    let key = SessionKey {
        project: ProjectKey::from_cwd(cwd),
        id: SessionId::new("pty-performance"),
    };
    let time = 1_790_000_000_000;
    let header = SessionHeader::new(key.id.clone(), Some(cwd.into()), time);
    let backend = JsonlBackend::new(root.join("sessions"), JsonlCompression::Zstd, false);
    let id = key.id.clone();
    let prepared = backend
        .create(key, header)
        .expect("prepare fixture history");
    let events: Vec<_> = (1..=rounds as u64)
        .flat_map(|turn| fixture_turn(turn, time))
        .collect();
    backend
        .append_batch(prepared, 0, &events)
        .expect("write fixture history");
    application
        .switch_session_tail(id, 50)
        .expect("select fixture history");
}

fn fixture_turn(turn: u64, time: i64) -> [SessionEvent; 4] {
    let seq = (turn - 1) * 4;
    let time = time + seq as i64;
    let answer = format!(
        "历史记录 answer-{turn:05}\n\n- 中文列表和 a line of text to wrap when the dock narrows the conversation area.\n- [reference](https://example.test/round/{turn})\n\n```text\ncode-{turn:05}\n```"
    );
    [
        SessionEvent::new("turn/start", seq, time, payloads::turn_start(turn)),
        SessionEvent::new(
            "user/message",
            seq + 1,
            time + 1,
            payloads::user_message(&format!("question-{turn:05}")),
        )
        .append(Vec::new()),
        SessionEvent::new(
            "assistant/message",
            seq + 2,
            time + 2,
            payloads::assistant_message(
                turn,
                0,
                vec![serde_json::json!({"type": "text", "text": answer})],
                "fixture",
                "local",
                None,
            ),
        )
        .append(Vec::new()),
        SessionEvent::new(
            "turn/end",
            seq + 3,
            time + 3,
            payloads::turn_end(turn, &TurnEndReason::Completed),
        ),
    ]
}
