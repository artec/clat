use crate::dsh::client::DshClient;
use crate::dsh::ws::{self, FrameAssembler, WsMessage};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::time::{Duration, Instant};

pub(super) const PROMPT: &str = "clat timed question fixture";
pub(super) const CALL: &str = "clat-timed-question";
const PRESET: &str = "clat-timed";
const SECONDS: u64 = 8;

pub(super) fn write_timed_preset(home: &Path) {
    std::fs::write(
        home.join("cordis.patch.yml"),
        json!([{"insert": [{
            "id": "preset-clat-timed",
            "name": "@deepseek-ai/dsh-agent-preset",
            "config": {"id": PRESET, "plugins": [{
                "id": "tool-ask-user",
                "name": "@deepseek-ai/dsh-tool-ask-user",
                "config": {"mode": "timed", "timeout": SECONDS}
            }]}
        }]}])
        .to_string(),
    )
    .unwrap();
}

pub(super) fn exercise(client: &DshClient, port: u16, cookie: &str, home: &Path) {
    let session = crate::dsh::presets::create(client, &home.to_string_lossy(), PRESET).unwrap();
    let mut probe = Probe::connect(port, cookie);
    let ready = probe.next("events", "item");
    assert_eq!(ready["value"]["type"], "ready");
    let client_id = ready["value"]["clientId"].as_str().unwrap();
    super::model::enqueue(client, &session, PROMPT);
    let request = probe.question(&session);
    assert_eq!(
        request["request"]["wait"],
        json!({"callId": CALL, "timed": true})
    );

    probe.claim(&session);
    client
        .call(
            "$events/result",
            json!({
                "clientId": client_id, "eventId": request["eventId"],
                "outcome": {"kind": "rejected", "error": {
                    "name": "UserQuestionError", "code": "ASK_TIMED_OUT",
                    "message": "ask_user_question timed out before the user answered"
                }}
            }),
        )
        .expect("host accepts the native timeout outcome");
    probe.next("claim", "end");
    let continued = wait_for_question(client, &session, "active", "continued");
    assert_eq!(continued["questions"][0]["id"], "timed-fixture");

    let answers = [json!({"id": "timed-fixture", "selected": ["Beta"]})];
    let target = crate::dsh::questions::ReplyTarget {
        session: session.clone(),
        generation: 0,
        call_id: CALL.into(),
        request: uuid::Uuid::new_v4(),
    };
    assert!(crate::dsh::questions::answer(client, &target, &answers).unwrap());
    let settled = wait_for_question(client, &session, "settled", "");
    assert_eq!(settled["answers"], json!(answers));
    assert!(!crate::dsh::questions::answer(client, &target, &answers).unwrap());

    drop(probe);
    verify_disconnect_releases_wait(client, port, cookie, home);
}

fn verify_disconnect_releases_wait(client: &DshClient, port: u16, cookie: &str, home: &Path) {
    let session = crate::dsh::presets::create(client, &home.to_string_lossy(), PRESET).unwrap();
    let mut probe = Probe::connect(port, cookie);
    assert_eq!(probe.next("events", "item")["value"]["type"], "ready");
    super::model::enqueue(client, &session, PROMPT);
    let request = probe.question(&session);
    assert_eq!(request["request"]["wait"]["callId"], CALL);
    probe.claim(&session);
    drop(probe);

    // Disconnecting releases the claim. The Host retains the original deadline
    // and the question remains answerable even though no client sent a timeout.
    let continued = wait_for_question(client, &session, "active", "continued");
    assert_eq!(continued["questions"][0]["id"], "timed-fixture");
}

fn wait_for_question(client: &DshClient, session: &str, lane: &str, state: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        let projection = client
            .call(
                "session/projections",
                json!({"request": {"sessionId": session}}),
            )
            .unwrap();
        let lane_value = &projection["values"]["userQuestions"][lane];
        if let Some(record) = lane_value.as_array().and_then(|records| {
            records.iter().find(|record| {
                record["callId"] == CALL && (state.is_empty() || record["state"] == state)
            })
        }) {
            return record.clone();
        }
        assert!(
            Instant::now() < deadline,
            "question did not reach {lane}/{state}: {lane_value}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

struct Probe {
    socket: TcpStream,
    assembler: FrameAssembler,
    queued: VecDeque<Value>,
}

impl Probe {
    fn connect(port: u16, cookie: &str) -> Self {
        let mut probe = Self {
            socket: super::probe_mux_socket(port, cookie),
            assembler: FrameAssembler::new(),
            queued: VecDeque::new(),
        };
        probe.open("events", "$events", json!({}));
        probe
    }

    fn claim(&mut self, session: &str) {
        self.open(
            "claim",
            "userQuestions/attachWait",
            json!({"agentId": session, "callId": CALL}),
        );
        let remaining = self.next("claim", "item")["value"]["remainingMs"]
            .as_u64()
            .expect("host-computed remaining milliseconds");
        assert!(remaining > 0 && remaining <= SECONDS * 1000);
    }

    fn open(&mut self, stream: &str, endpoint: &str, args: Value) {
        self.socket
            .write_all(&ws::encode_client_text(
                &json!({"type": "open", "streamId": stream, "endpoint": endpoint,
                    "payload": {"args": args}})
                .to_string(),
            ))
            .unwrap();
    }

    fn question(&mut self, session: &str) -> Value {
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            let frame = self.next("events", "item");
            let item = &frame["value"];
            if item["event"] == "user-questions/request" && item["agentId"] == session {
                return item.clone();
            }
            assert!(Instant::now() < deadline, "missing timed waterfall request");
        }
    }

    fn next(&mut self, stream: &str, kind: &str) -> Value {
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            if let Some(index) = self
                .queued
                .iter()
                .position(|frame| frame["streamId"] == stream)
            {
                let frame = self.queued.remove(index).unwrap();
                assert_eq!(frame["type"], kind, "{frame}");
                return frame;
            }
            assert!(Instant::now() < deadline, "missing {kind} for {stream}");
            let mut bytes = [0; 4096];
            let count = self.socket.read(&mut bytes).unwrap();
            assert_ne!(count, 0, "host closed the mux");
            for message in self.assembler.push(&bytes[..count]).unwrap() {
                match message {
                    WsMessage::Text(text) => {
                        self.queued.push_back(serde_json::from_str(&text).unwrap())
                    }
                    WsMessage::Ping(payload) => self
                        .socket
                        .write_all(&ws::encode_client_pong(&payload))
                        .unwrap(),
                    WsMessage::Closed(reason) | WsMessage::Failed(reason) => {
                        panic!("host mux: {reason}")
                    }
                }
            }
        }
    }
}
