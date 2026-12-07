use crate::dsh::{
    backend::DshEvent,
    client::DshClient,
    frames::{AssistantStream, DshFrame},
    queue::{Delivery, Operation},
};
use base64::Engine as _;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

const CHANGE_PROMPT: &str = "clat file change fixture";
const CHANGE_TOOL_ID: &str = "clat-change-fixture";
const CHANGE_FILE: &str = "clat-change-witness.txt";
const APPROVAL_PROMPT: &str = "clat workspace approval fixture";
const APPROVAL_TOOL_ID: &str = "clat-approval-fixture";
const APPROVAL_FILE: &str = "clat-approval-witness.txt";
const CHILD_PARENT_PROMPT: &str = "clat start a subagent fixture";
const CHILD_TOOL_CALL: &str = "clat-subagent-tool-call";
const CHILD_LABEL: &str = "Inspect the fixture";
const CHILD_TASK: &str = "Read the synthetic fixture and wait for cancellation.";
const REVIEW_PLAN: &str = "# Fixture plan\n\nVerify the review response.";
const REJECT_REVIEW: (&str, &str) = ("clat revise plan fixture", "clat-plan-revise");
const ACCEPT_REVIEW: (&str, &str) = ("clat approve plan fixture", "clat-plan-approve");
const QUESTION_FIXTURES: [(&str, &str); 2] = [
    ("clat cancel question fixture", "clat-cancel-question"),
    ("clat answer question fixture", "clat-answer-question"),
];

pub(super) struct Server {
    pub(super) url: String,
    first: mpsc::Receiver<bool>,
    release: mpsc::Sender<()>,
    stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Server {
    pub(super) fn open() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (notify, first) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let worker = std::thread::spawn(move || {
            let mut held = 0;
            while !stopped.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _)) => mock_reply(stream, &mut held, &notify, &wait),
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => panic!("mock provider socket: {error}"),
                }
            }
        });
        Self {
            url,
            first,
            release,
            stop,
            worker: Some(worker),
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.release.send(());
        let _ = self.worker.take().unwrap().join();
    }
}

fn mock_reply(
    mut stream: TcpStream,
    held: &mut usize,
    notify: &mpsc::Sender<bool>,
    wait: &mpsc::Receiver<()>,
) {
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let Ok((request, body)) = read_request(&stream) else {
        return;
    };
    if request.starts_with("GET ") {
        let data = json!({"object": "list", "data": [{"id": "deepseek-v4-flash", "object": "model", "owned_by": "deepseek"}]}).to_string();
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
            data.len()
        );
        return;
    }
    if emit_timed_question(&mut stream, &body)
        || emit_subagent(&mut stream, &body)
        || emit_plan_review(&mut stream, &body)
        || emit_fixture_tool(&mut stream, &body)
    {
        return;
    }
    let events = [
        json!({"type":"message_start","message":{"id":"fixture", "model":"deepseek-v4-flash", "usage":{"input_tokens":10,"output_tokens":0}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"fixture response"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":3}}),
        json!({"type":"message_stop"}),
    ].map(|event| format!("data: {event}\n\n"));
    let len: usize = events.iter().map(String::len).sum();
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n"
    );
    for event in &events[..3] {
        let _ = stream.write_all(event.as_bytes());
    }
    let marker = ["clat running fixture", "clat cancellation fixture"];
    let child = body.contains(CHILD_TASK) && !body.contains(CHILD_PARENT_PROMPT);
    if child
        || marker
            .get(*held)
            .is_some_and(|marker| body.contains(marker))
    {
        if !child {
            *held += 1;
        }
        let _ = notify.send(received_fixture_image(&body));
        let _ = wait.recv_timeout(Duration::from_secs(15));
    }
    for event in &events[3..] {
        let _ = stream.write_all(event.as_bytes());
    }
}

fn emit_timed_question(stream: &mut TcpStream, body: &str) -> bool {
    if body.contains(super::questions::PROMPT) && !body.contains(super::questions::CALL) {
        emit_tool_call(
            stream,
            super::questions::CALL,
            "ask_user_question",
            json!({"questions": [{
                "id": "timed-fixture",
                "question": "Which option?",
                "options": [{"label": "Alpha"}, {"label": "Beta"}]
            }]}),
        );
        return true;
    }
    false
}

fn emit_subagent(stream: &mut TcpStream, body: &str) -> bool {
    if !body.contains(CHILD_PARENT_PROMPT) || body.contains(CHILD_TOOL_CALL) {
        return false;
    }
    emit_tool_call(
        stream,
        CHILD_TOOL_CALL,
        "subagent",
        json!({
            "name": "fixture-child",
            "description": CHILD_LABEL,
            "prompt": CHILD_TASK,
        }),
    );
    true
}

fn emit_plan_review(stream: &mut TcpStream, body: &str) -> bool {
    let Some((_, id)) = [ACCEPT_REVIEW, REJECT_REVIEW]
        .into_iter()
        .find(|(prompt, id)| body.contains(prompt) && !body.contains(id))
    else {
        return false;
    };
    emit_tool_call(stream, id, "exit_plan_mode", json!({"plan": REVIEW_PLAN}));
    true
}

fn emit_fixture_tool(stream: &mut TcpStream, body: &str) -> bool {
    if body.contains("clat background job fixture") && !body.contains("clat-job-fixture") {
        emit_tool_call(
            stream,
            "clat-job-fixture",
            "bash",
            json!({
                "command": "printf 'synthetic job output\n'; sleep 35",
                "description": "CLAT fixture background job",
                "run_in_background": true
            }),
        );
        return true;
    }
    if body.contains(CHANGE_PROMPT) && !body.contains(CHANGE_TOOL_ID) {
        emit_tool_call(
            stream,
            CHANGE_TOOL_ID,
            "write",
            json!({
                "file_path": CHANGE_FILE, "content": "after the CLAT fixture\n"
            }),
        );
        return true;
    }
    if body.contains(APPROVAL_PROMPT) && !body.contains(APPROVAL_TOOL_ID) {
        emit_tool_call(
            stream,
            APPROVAL_TOOL_ID,
            "write",
            json!({
                "file_path": APPROVAL_FILE,
                "content": "the fixture may only write after approval\n",
                "sandbox_permissions": "workspace-write",
                "justification": "temporary fixture file inside the test workspace"
            }),
        );
        return true;
    }
    if let Some((_, id)) = QUESTION_FIXTURES
        .iter()
        .find(|(prompt, id)| body.contains(prompt) && !body.contains(id))
    {
        emit_tool_call(
            stream,
            id,
            "ask_user_question",
            json!({"questions": [{
                "id":"fixture-question",
                "question":"Which fixture option?",
                "multi_select": *id == QUESTION_FIXTURES[1].1,
                "options":[{"label":"Alpha"}, {"label":"Beta"}],
            }]}),
        );
        return true;
    }
    false
}

fn received_fixture_image(body: &str) -> bool {
    let Ok(request) = serde_json::from_str::<Value>(body) else {
        return false;
    };
    request["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|message| message["role"] == "user")
        .flat_map(|message| message["content"].as_array().into_iter().flatten())
        .filter(|part| part["type"] == "image" && part["source"]["media_type"] == "image/png")
        .filter_map(|part| part["source"]["data"].as_str())
        .any(|data| {
            base64::engine::general_purpose::STANDARD
                .decode(data)
                .ok()
                .and_then(|bytes| image::load_from_memory(&bytes).ok())
                .is_some_and(|image| {
                    image.width() == 16
                        && image.height() == 16
                        && image.to_rgba8().get_pixel(2, 2).0 == [3, 20, 90, 255]
                })
        })
}

fn emit_tool_call(stream: &mut TcpStream, id: &str, tool: &str, input: Value) {
    let events = [
        json!({"type":"message_start","message":{"id":"fixture-job", "model":"deepseek-v4-flash", "usage":{"input_tokens":10,"output_tokens":0}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":id,"name":tool,"input":{}}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":input.to_string()}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":3}}),
        json!({"type":"message_stop"}),
    ].map(|event| format!("data: {event}\n\n")).join("");
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{events}",
        events.len()
    );
}

pub(super) fn read_request(stream: &TcpStream) -> std::io::Result<(String, String)> {
    let mut reader = BufReader::new(stream);
    let mut request = String::new();
    reader.read_line(&mut request)?;
    let mut size = 0;
    for _ in 0..64 {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            size = value.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0u8; size.min(2_000_000)];
    reader.read_exact(&mut body)?;
    Ok((request, String::from_utf8_lossy(&body).into_owned()))
}

pub(super) struct BusyPeer<'a> {
    pub other: &'a DshClient,
    pub port: u16,
    pub cookie: &'a str,
}

pub(super) fn exercise(
    client: &DshClient,
    peer: BusyPeer<'_>,
    session: &str,
    provider: &Server,
    frames: &mpsc::Receiver<DshEvent>,
    home: &std::path::Path,
) -> String {
    exercise_initial_image(client, session, provider, home);
    super::cross::exercise_while_busy(client, peer.other, peer.port, peer.cookie, session);
    enqueue(client, session, "original queued text");
    let pending = queue(client, session);
    let id = pending[0]["id"]
        .as_str()
        .expect("host queue identity")
        .to_owned();
    assert_eq!(pending[0]["placement"], "queued");
    Operation::Edit {
        id: id.clone(),
        text: "edited queued text".into(),
    }
    .execute(client, session)
    .unwrap();
    assert_eq!(
        queue(client, session)[0]["content"][0]["text"],
        "edited queued text"
    );
    Operation::Remove { id, recall: None }
        .execute(client, session)
        .unwrap();
    assert_eq!(queue(client, session), json!([]));
    verify_attachment(client, session, home);
    verify_pending_steering(client, session);
    verify_native_prompt_idempotency(client, session);
    provider.release.send(()).unwrap();
    wait_for_completed_stream(frames);
    verify_usage_and_empty_changes(client, session);
    let fork = crate::dsh::files::fork_session(client, session).expect("fork completed turn");
    assert_ne!(fork, session);
    verify_fork_history(client, session, &fork);
    let reference = crate::dsh::references::sessions(client, session, &fork);
    assert!(
        reference.iter().any(|row| {
            row.mention
                .split_once("](dsh-session:")
                .and_then(|(_, encoded)| encoded.strip_suffix(')'))
                .and_then(|encoded| {
                    base64::engine::general_purpose::URL_SAFE_NO_PAD
                        .decode(encoded)
                        .ok()
                })
                .and_then(|bytes| serde_json::from_slice::<String>(&bytes).ok())
                .is_some_and(|id| id == fork)
        }),
        "{reference:?}"
    );
    fork
}

fn verify_fork_history(client: &DshClient, source: &str, completed_fork: &str) {
    let events = |session: &str| {
        let result = client
            .call(
                "session/events",
                json!({"request": {
                    "address": {"kind": "session", "sessionId": session}, "maxMessages": 100
                }}),
            )
            .expect("native history of source or child");
        result["records"]
            .as_array()
            .expect("history records")
            .iter()
            .map(|record| record["event"].clone())
            .collect::<Vec<_>>()
    };
    let before = events(source);
    let boundary = before
        .iter()
        .find(|event| event["type"] == "user/message")
        .expect("persisted prompt");
    let seq = boundary["seq"].as_u64().expect("persisted prompt sequence");
    assert!(events(completed_fork).iter().any(|event| {
        event["type"] == "assistant/message" && event["seq"].as_u64().unwrap() > seq
    }));
    let result = client
        .call(
            "session/fork",
            json!({"request": {"sessionId": source, "atSeq": seq, "allowMigration": false}}),
        )
        .expect("DSH forks at the explicit inclusive boundary");
    let child = result["sessionId"].as_str().expect("fork child id");
    assert_ne!(child, source);
    assert_ne!(child, completed_fork);
    let inherited = events(child);
    assert!(inherited.contains(boundary));
    assert!(inherited.iter().any(|event| {
        event["type"] == "session/end-seed" && event["seq"].as_u64() == Some(seq + 1)
    }));
    assert!(
        inherited
            .iter()
            .all(|event| event["type"] != "assistant/message")
    );
    assert_eq!(events(source), before, "fork must leave the source intact");
}

pub(super) fn exercise_cancel(
    client: &DshClient,
    session: &str,
    provider: &Server,
    frames: &mpsc::Receiver<DshEvent>,
) {
    const QUEUED_TEXT: &str = "retain this prompt after cancellation";
    enqueue(client, session, "clat cancellation fixture");
    provider
        .first
        .recv_timeout(Duration::from_secs(10))
        .expect("the cancellation turn reaches the provider");
    enqueue(client, session, QUEUED_TEXT);
    let pending = queue(client, session);
    assert_eq!(pending[0]["content"][0]["text"], QUEUED_TEXT);
    let id = pending[0]["id"].as_str().expect("queued prompt identity");

    crate::dsh::backend::cancel_session(client, session).expect("native stop receipt");

    let deadline = Instant::now() + Duration::from_secs(12);
    let mut aborted = false;
    while let Ok(frame) = frames.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        let DshEvent::Frame {
            frame: DshFrame::SessionEvent { session_id, event },
            ..
        } = frame
        else {
            continue;
        };
        if session_id != session {
            continue;
        }
        if event.event_type == "turn/end" && event.data["reason"]["kind"] == "aborted" {
            aborted = true;
            provider.release.send(()).unwrap();
            if queue(client, session)
                .as_array()
                .is_some_and(|items| items.iter().any(|item| item["id"] == id))
            {
                return;
            }
        }
        if aborted
            && event.event_type == "user/message"
            && event.data["content"]
                .as_array()
                .is_some_and(|parts| parts.iter().any(|part| part["text"] == QUEUED_TEXT))
        {
            return;
        }
    }
    panic!("aborted turn and retained prompt were not both observed (aborted={aborted})");
}

pub(super) fn exercise_subagent(client: &DshClient, home: &std::path::Path, provider: &Server) {
    use crate::dsh::subagents::{self, Action, Reply};

    let parent = crate::dsh::presets::create(client, &home.to_string_lossy(), "standard").unwrap();
    enqueue(client, &parent, CHILD_PARENT_PROMPT);
    provider
        .first
        .recv_timeout(Duration::from_secs(12))
        .expect("live child reaches the fixture model");
    let projection = client
        .call(
            "session/projections",
            json!({"request": {"sessionId": parent}}),
        )
        .unwrap();
    let child = subagents::catalog(projection["values"].get("subagentCatalog"))
        .into_iter()
        .find(|entry| entry.label.as_deref() == Some(CHILD_LABEL))
        .expect("parent exposes its actual child");
    assert_eq!(child.mode, "continuable");
    let Reply::History(text) = Action::History.execute(client, &parent, &child).unwrap() else {
        panic!("expected child history");
    };
    assert!(text.contains(CHILD_TASK), "{text}");
    assert!(matches!(
        Action::Interrupt.execute(client, &parent, &child),
        Ok(Reply::Interrupted)
    ));
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let result = client.call("session/events", json!({"request": {
            "address": {"kind":"subagent", "parentSessionId":parent, "childSessionId":child.id, "mode":child.mode},
            "maxMessages": 10
        }})).unwrap();
        if result["records"].as_array().unwrap().iter().any(|record| {
            record["event"]["type"] == "turn/end"
                && record["event"]["data"]["reason"]["kind"] == "aborted"
        }) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the child did not journal an aborted turn"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    provider.release.send(()).unwrap();
}

fn exercise_initial_image(
    client: &DshClient,
    session: &str,
    provider: &Server,
    home: &std::path::Path,
) {
    let image = home.join("live fixture image.png");
    image::RgbaImage::from_pixel(16, 16, image::Rgba([3, 20, 90, 255]))
        .save(&image)
        .unwrap();
    Operation::Enqueue {
        prompt_id: uuid::Uuid::new_v4(),
        retry: false,
        text: "clat running fixture".into(),
        draft: 0,
        attachments: vec![crate::dsh::queue::DraftPart::Image(image)],
        delivery: Delivery::Immediate,
    }
    .execute(client, session)
    .expect("native host accepts PNG");
    assert!(
        provider
            .first
            .recv_timeout(Duration::from_secs(10))
            .expect("local provider receives image prompt"),
        "the local Messages provider must receive the fixture PNG as native image content"
    );
}

fn verify_native_prompt_idempotency(client: &DshClient, session: &str) {
    let submission = Operation::Enqueue {
        prompt_id: uuid::Uuid::new_v4(),
        retry: false,
        text: "submit once across uncertain receipts".into(),
        draft: 0,
        attachments: Vec::new(),
        delivery: Delivery::Queued,
    };
    // Bypass client reconciliation so both sends reach the native write route.
    submission.execute(client, session).unwrap();
    submission.execute(client, session).unwrap();
    let pending = queue(client, session);
    let items = pending.as_array().unwrap();
    assert_eq!(items.len(), 1, "DSH admits an exact request identity once");
    Operation::Remove {
        id: items[0]["id"].as_str().unwrap().into(),
        recall: None,
    }
    .execute(client, session)
    .unwrap();
    submission.execute(client, session).unwrap();
    assert_eq!(
        queue(client, session),
        json!([]),
        "a retired prompt must not re-enter"
    );
}

fn verify_pending_steering(client: &DshClient, session: &str) {
    Operation::Enqueue {
        prompt_id: uuid::Uuid::new_v4(),
        retry: false,
        text: "pending steering fixture".into(),
        draft: 0,
        attachments: Vec::new(),
        delivery: Delivery::Steer,
    }
    .execute(client, session)
    .expect("host accepts direct steering during a held generation");
    enqueue(client, session, "promote this fixture");
    let pending = queue(client, session);
    let next_turn = pending
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["placement"] == "queued")
        .unwrap();
    Operation::Promote {
        id: next_turn["id"].as_str().unwrap().into(),
    }
    .execute(client, session)
    .expect("host promotes the queued message");
    let projection = client
        .call(
            "session/projections",
            json!({"request": {"sessionId": session}}),
        )
        .unwrap();
    let steering = crate::dsh::queue::pending_steering(projection.pointer("/values/inbox"));
    assert_eq!(steering.len(), 2);
    assert_eq!(
        steering[0].text().as_deref(),
        Some("pending steering fixture")
    );
    assert_eq!(steering[1].text().as_deref(), Some("promote this fixture"));
    for item in steering {
        let action = Operation::Remove {
            id: item.id,
            recall: None,
        };
        action
            .execute(client, session)
            .expect("host removes pending steering by identity");
        assert_eq!(
            action.execute(client, session).unwrap_err().code,
            "session/queue-item-not-found"
        );
    }
    assert_eq!(queue(client, session), json!([]));
}

fn verify_usage_and_empty_changes(client: &DshClient, session: &str) {
    let projected = client
        .call(
            "session/projections",
            json!({"request": {"sessionId": session}}),
        )
        .unwrap();
    assert!(
        projected["values"]["tokenUsage"]["uncachedInputTokens"]
            .as_u64()
            .is_some_and(|count| count > 0)
    );
    assert!(
        projected["values"]["contextPressure"]["projectedTokens"]
            .as_u64()
            .is_some_and(|count| count > 0)
    );
    let empty = crate::dsh::changes::Query::Summary { seq: 0 }
        .execute(client, session)
        .unwrap_err();
    assert_eq!(empty.code, "http-404");
}

pub(super) fn exercise_changes(
    client: &DshClient,
    session: &str,
    frames: &mpsc::Receiver<DshEvent>,
    home: &std::path::Path,
) {
    use crate::dsh::changes::{Query, Reply};
    use crate::dsh::commands::{CommandOutcome, Submission, submit};

    let path = home.join(CHANGE_FILE);
    std::fs::write(&path, "before the CLAT fixture\n").unwrap();
    assert!(matches!(
        submit(client, session, "/permission workspace-write").unwrap(),
        Submission::Executed(execution) if matches!(execution.result, CommandOutcome::Success { .. })
    ));
    enqueue(client, session, CHANGE_PROMPT);
    let seq = wait_for_workspace_change(session, frames);
    assert_eq!(
        std::fs::read_to_string(path).unwrap(),
        "after the CLAT fixture\n"
    );

    let Reply::Summary(summary) = (Query::Summary { seq }).execute(client, session).unwrap() else {
        panic!("expected the host turn summary");
    };
    let (index, file) = summary
        .files
        .iter()
        .enumerate()
        .find(|(_, file)| file.display == CHANGE_FILE)
        .unwrap_or_else(|| panic!("fixture file missing from {summary:?}"));
    assert_eq!((file.added, file.deleted), (1, 1));
    let Reply::Diff(diff) = (Query::Diff { seq, index })
        .execute(client, session)
        .unwrap()
    else {
        panic!("expected a text diff for the fixture");
    };
    assert!(diff.contains("-before the CLAT fixture\n"), "{diff}");
    assert!(diff.contains("+after the CLAT fixture\n"), "{diff}");
}

fn wait_for_workspace_change(session: &str, frames: &mpsc::Receiver<DshEvent>) -> u64 {
    let deadline = Instant::now() + Duration::from_secs(12);
    while let Ok(frame) = frames.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        if let DshEvent::Frame {
            frame: DshFrame::SessionEvent { session_id, event },
            ..
        } = frame
            && session_id == session
            && event.event_type == "workspace/changes"
        {
            return event.seq;
        }
    }
    panic!("the real host did not publish the workspace change");
}

pub(super) fn exercise_approval_delegation(
    client: &DshClient,
    session: &str,
    frames: &mpsc::Receiver<DshEvent>,
    home: &std::path::Path,
    controller: &crate::dsh::mux::MuxController,
) {
    use crate::dsh::backend::{DshTask, run_task};
    use crate::dsh::commands::{CommandOutcome, Submission, submit};

    assert!(matches!(
        submit(client, session, "/permission read-only").unwrap(),
        Submission::Executed(execution) if matches!(execution.result, CommandOutcome::Success { .. })
    ));
    enqueue(client, session, APPROVAL_PROMPT);
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut delegated = false;
    while let Ok(frame) = frames.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        let DshEvent::Frame { frame, .. } = frame else {
            continue;
        };
        match frame {
            DshFrame::ApprovalRequested {
                rpc_id,
                session_id,
                call_id,
                ..
            } if session_id == session && call_id.as_deref() == Some(APPROVAL_TOOL_ID) => {
                assert!(!home.join(APPROVAL_FILE).exists());
                let reply = run_task(
                    &DshTask::DelegateInteraction { rpc_id },
                    &mut client.clone(),
                    &mut 0,
                    Some(controller),
                );
                assert!(reply.is_none(), "delegation failed: {reply:?}");
                delegated = true;
            }
            DshFrame::SessionEvent { session_id, event }
                if delegated && session_id == session && event.event_type == "approval/decided" =>
            {
                assert_eq!(event.data["outcome"], "unavailable");
                assert!(!home.join(APPROVAL_FILE).exists());
                wait_for_completed_stream(frames);
                return;
            }
            _ => {}
        }
    }
    panic!("the real host did not finish the delegated approval (delegated={delegated})");
}

pub(super) fn exercise_cross_client_approval(
    client: &DshClient,
    port: u16,
    cookie: &str,
    home: &std::path::Path,
) {
    use crate::dsh::backend::{DshTask, approval_response, run_task};
    use crate::dsh::commands::{CommandOutcome, Submission, submit};
    use std::sync::atomic::AtomicU64;

    let witness = home.join(APPROVAL_FILE);
    for (winning, late) in [("rejected", "allowed-once"), ("allowed-once", "rejected")] {
        let session = crate::dsh::presets::create(client, &home.to_string_lossy(), "standard")
            .expect("new approval session");
        assert!(matches!(
            submit(client, &session, "/permission read-only").unwrap(),
            Submission::Executed(execution) if matches!(execution.result, CommandOutcome::Success { .. })
        ));
        let epoch = Arc::new(AtomicU64::new(1));
        let (left_tx, left_rx) = mpsc::sync_channel(64);
        let (right_tx, right_rx) = mpsc::sync_channel(64);
        let left = crate::dsh::mux::open(port, cookie, Some(&session), left_tx, 1, &epoch).unwrap();
        let right =
            crate::dsh::mux::open(port, cookie, Some(&session), right_tx, 1, &epoch).unwrap();
        let left_client = ready_for_interactions(&left);
        let right_client = ready_for_interactions(&right);
        assert_ne!(left_client, right_client);

        enqueue(client, &session, APPROVAL_PROMPT);
        let left_delivery = receive_approval(&left_rx, &session);
        let right_delivery = receive_approval(&right_rx, &session);
        assert!(!witness.exists(), "write must wait for a user decision");
        let reply = run_task(
            &DshTask::Respond {
                rpc_id: right_delivery.clone(),
                result: approval_response(&session, &right_delivery, winning),
            },
            &mut client.clone(),
            &mut 0,
            Some(&right),
        );
        assert!(reply.is_none(), "{reply:?}");
        verify_approval_settlement(&left_rx, &session, &left_delivery, winning);

        // The losing client's conflicting late answer is a host no-op.
        let reply = run_task(
            &DshTask::Respond {
                rpc_id: left_delivery.clone(),
                result: approval_response(&session, &left_delivery, late),
            },
            &mut client.clone(),
            &mut 0,
            Some(&left),
        );
        assert!(
            reply.is_none(),
            "a transport receipt cannot confirm the decision: {reply:?}"
        );
        wait_for_completed_stream(&left_rx);
        if winning == "allowed-once" {
            assert_eq!(
                std::fs::read_to_string(&witness).unwrap(),
                "the fixture may only write after approval\n"
            );
        } else {
            assert!(
                !witness.exists(),
                "a late allow must not override rejection"
            );
        }
        epoch.store(2, Ordering::Release);
    }
}

fn ready_for_interactions(controller: &crate::dsh::mux::MuxController) -> String {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        if let Some(id) = controller.client_id.lock().unwrap().clone() {
            return id;
        }
        assert!(Instant::now() < deadline, "missing DSH event client ID");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn receive_approval(frames: &mpsc::Receiver<DshEvent>, session: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(12);
    while let Ok(event) = frames.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        if let DshEvent::Frame {
            frame:
                DshFrame::ApprovalRequested {
                    rpc_id,
                    session_id,
                    call_id,
                    ..
                },
            ..
        } = event
            && session_id == session
            && call_id.as_deref() == Some(APPROVAL_TOOL_ID)
        {
            return rpc_id;
        }
    }
    panic!("missing approval delivery on a participating DSH connection");
}

fn verify_approval_settlement(
    frames: &mpsc::Receiver<DshEvent>,
    session: &str,
    delivery: &str,
    outcome: &str,
) {
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut cancelled = false;
    let mut audited = false;
    while let Ok(event) = frames.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        let DshEvent::Frame { frame, .. } = event else {
            continue;
        };
        match frame {
            DshFrame::ApprovalResolved {
                session_id,
                approval_id,
                outcome,
            } if session_id == session => {
                assert_eq!(approval_id, delivery, "resolve the active delivery only");
                assert_eq!(outcome, "cancelled");
                cancelled = true;
            }
            DshFrame::SessionEvent { session_id, event }
                if session_id == session && event.event_type == "approval/decided" =>
            {
                assert_eq!(event.data["outcome"], outcome);
                assert!(event.data["id"].as_str().is_some_and(|id| !id.is_empty()));
                audited = true;
            }
            DshFrame::SessionEvent { session_id, event }
                if session_id == session && event.event_type == "turn/end" =>
            {
                panic!("turn ended before approval settlement was delivered");
            }
            _ => {}
        }
        if cancelled && audited {
            return;
        }
    }
    panic!("missing approval settlement: cancelled={cancelled}, audited={audited}");
}

fn verify_attachment(client: &DshClient, session: &str, home: &std::path::Path) {
    let path = home.join("attachment with spaces.txt");
    std::fs::write(&path, "native attachment test").unwrap();
    Operation::Enqueue {
        prompt_id: uuid::Uuid::new_v4(),
        retry: false,
        text: String::new(),
        draft: 0,
        delivery: Delivery::Queued,
        attachments: vec![crate::dsh::queue::DraftPart::File(path)],
    }
    .execute(client, session)
    .expect("send native staged file receipt");
    let pending = queue(client, session);
    let item = &pending[0];
    assert_eq!(item["content"][0]["type"], "file", "{item}");
    Operation::Remove {
        id: item["id"].as_str().unwrap().into(),
        recall: None,
    }
    .execute(client, session)
    .unwrap();
}

fn wait_for_completed_stream(frames: &mpsc::Receiver<DshEvent>) {
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut used_native_chunk = false;
    while let Ok(event) = frames.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        match event {
            DshEvent::Frame {
                frame:
                    DshFrame::AssistantStream {
                        frame: AssistantStream::Chunk { chunk, .. },
                        ..
                    },
                ..
            } if chunk["type"] == "text-delta" => used_native_chunk = true,
            DshEvent::Frame {
                frame: DshFrame::SessionEvent { event, .. },
                ..
            } if event.event_type == "turn/end" => {
                assert!(
                    used_native_chunk,
                    "expected native text delta before the durable turn completed"
                );
                return;
            }
            _ => {}
        }
    }
    panic!("native assistant stream did not finish before the deadline");
}

pub(super) fn exercise_questions(
    client: &DshClient,
    session: &str,
    frames: &mpsc::Receiver<DshEvent>,
    controller: &crate::dsh::mux::MuxController,
) {
    use crate::dsh::backend::{
        DshTask, question_answer_entry, question_answer_response, question_cancelled_response,
        run_task,
    };

    let answer = question_answer_response(
        session,
        vec![question_answer_entry(
            &json!("fixture-question"),
            vec!["Alpha".into(), "Beta".into()],
            Some("fixture custom choice".into()),
        )],
    );
    for ((prompt, _), result, multiple, expected) in [
        (
            QUESTION_FIXTURES[0],
            question_cancelled_response(),
            false,
            &["the user cancelled ask_user_question"][..],
        ),
        (
            QUESTION_FIXTURES[1],
            answer,
            true,
            &["Alpha", "Beta", "fixture custom choice"][..],
        ),
    ] {
        enqueue(client, session, prompt);
        let rpc_id = receive_fixture_question(frames, session, multiple);
        let reply = run_task(
            &DshTask::Respond { rpc_id, result },
            &mut client.clone(),
            &mut 0,
            Some(controller),
        );
        assert!(reply.is_none(), "{reply:?}");
        verify_fixture_question_result(frames, session, expected);
        wait_for_completed_stream(frames);
    }
}

pub(super) fn exercise_plan_review(
    client: &DshClient,
    session: &str,
    frames: &mpsc::Receiver<DshEvent>,
    controller: &crate::dsh::mux::MuxController,
) {
    use crate::dsh::backend::{DshTask, question_answer_entry, question_answer_response, run_task};
    use crate::dsh::commands::{CommandOutcome, Submission, submit};

    assert!(matches!(
        submit(client, session, "/plan").unwrap(),
        Submission::Executed(execution) if matches!(execution.result, CommandOutcome::Success { .. })
    ));
    let feedback = "Please add an acceptance case.";
    for ((prompt, call), selected, custom, expected, active) in [
        (REJECT_REVIEW, vec![], Some(feedback.into()), feedback, true),
        (
            ACCEPT_REVIEW,
            vec!["Approve".into()],
            None,
            "Plan approved",
            false,
        ),
    ] {
        enqueue(client, session, prompt);
        let rpc_id = receive_plan_review(frames, session, call);
        let result = question_answer_response(
            session,
            vec![question_answer_entry(
                &json!("plan-review"),
                selected,
                custom,
            )],
        );
        let reply = run_task(
            &DshTask::Respond { rpc_id, result },
            &mut client.clone(),
            &mut 0,
            Some(controller),
        );
        assert!(reply.is_none(), "{reply:?}");
        verify_fixture_question_result(frames, session, &[expected]);
        wait_for_completed_stream(frames);
        let state = client
            .call(
                "session/projections",
                json!({"request": {"sessionId": session}}),
            )
            .unwrap();
        assert_eq!(state["values"]["plan"]["active"], active);
    }
}

fn receive_plan_review(frames: &mpsc::Receiver<DshEvent>, session: &str, call: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(12);
    while let Ok(frame) = frames.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        if let DshEvent::Frame {
            frame:
                DshFrame::QuestionRequested {
                    rpc_id,
                    session_id,
                    questions,
                    ..
                },
            ..
        } = frame
            && session_id == session
            && questions[0]["intent"]["callId"] == call
        {
            assert_eq!(questions[0]["id"], "plan-review");
            assert_eq!(questions[0]["intent"]["approve"], "Approve");
            assert_eq!(questions[0]["detail"], REVIEW_PLAN);
            return rpc_id;
        }
    }
    panic!("the host did not deliver plan review for {call}");
}

fn receive_fixture_question(
    frames: &mpsc::Receiver<DshEvent>,
    session: &str,
    multiple: bool,
) -> String {
    let deadline = Instant::now() + Duration::from_secs(12);
    while let Ok(frame) = frames.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        if let DshEvent::Frame {
            frame:
                DshFrame::QuestionRequested {
                    rpc_id,
                    session_id,
                    questions,
                    ..
                },
            ..
        } = frame
            && session_id == session
        {
            assert_eq!(questions[0]["id"], "fixture-question", "{questions}");
            assert_eq!(questions[0]["options"][0]["label"], "Alpha");
            assert_eq!(questions[0]["multiSelect"], multiple);
            return rpc_id;
        }
    }
    panic!("host never delivered the native question");
}

fn verify_fixture_question_result(
    frames: &mpsc::Receiver<DshEvent>,
    session: &str,
    expected: &[&str],
) {
    let deadline = Instant::now() + Duration::from_secs(12);
    while let Ok(frame) = frames.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        if let DshEvent::Frame {
            frame: DshFrame::SessionEvent { session_id, event },
            ..
        } = frame
            && session_id == session
            && event.event_type == "tool/result"
        {
            let result = event.data.to_string();
            assert!(
                expected.iter().all(|part| result.contains(part)),
                "{result}"
            );
            return;
        }
    }
    panic!("host never recorded the native question result");
}

pub(super) fn enqueue(client: &DshClient, session: &str, text: &str) {
    Operation::Enqueue {
        prompt_id: uuid::Uuid::new_v4(),
        retry: false,
        text: text.into(),
        draft: 0,
        attachments: Vec::new(),
        delivery: Delivery::Queued,
    }
    .execute(client, session)
    .unwrap();
}

fn queue(client: &DshClient, session: &str) -> Value {
    let value = client
        .call("session/state", json!({"request":{"sessionId":session}}))
        .unwrap();
    value["queue"].clone()
}
