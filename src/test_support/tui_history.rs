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
    let id = seed_journal(root, project, rounds, false);
    application
        .switch_session_tail(id, 50)
        .expect("select fixture history");
}

pub fn seed_dsh_tui_journal(root: &Path, project: &Path, rounds: usize) {
    seed_journal(root, project, rounds, true);
}

fn seed_journal(root: &Path, project: &Path, rounds: usize, native_steps: bool) -> SessionId {
    let cwd = project.canonicalize().expect("fixture project cwd");
    let cwd = cwd.to_str().expect("UTF-8 fixture project cwd");
    let key = SessionKey {
        project: ProjectKey::from_cwd(cwd),
        id: SessionId::new("pty-performance"),
    };
    let time = 1_790_000_000_000;
    let mut header = SessionHeader::new(key.id.clone(), Some(cwd.into()), time);
    if native_steps {
        header.agent_preset = Some("standard".into());
    }
    let sessions = root.join("sessions");
    std::fs::create_dir_all(&sessions).expect("create fixture session root");
    let backend = JsonlBackend::new(sessions, JsonlCompression::Zstd, false);
    let id = key.id.clone();
    let prepared = backend
        .create(key, header)
        .expect("prepare fixture history");
    let mut events = Vec::new();
    for turn in 1..=rounds as u64 {
        let [start, user, mut assistant, end] = fixture_turn(turn, time);
        events.extend([start, user]);
        if native_steps {
            assistant.data["step"] = serde_json::json!(1);
            events.push(SessionEvent::new(
                "step/start",
                0,
                assistant.time,
                payloads::step_start(turn, 1),
            ));
            events.push(assistant);
            events.push(SessionEvent::new(
                "step/end",
                0,
                end.time,
                payloads::step_end(turn, 1),
            ));
        } else {
            events.push(assistant);
        }
        events.push(end);
    }
    for (index, event) in events.iter_mut().enumerate() {
        event.seq = index as u64;
    }
    backend
        .append_batch(prepared, 0, &events)
        .expect("write fixture history");
    id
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
