//! DV-9/S3：Typert Gateway 的 mux 连接（`/api/remote.mux`，research
//! §3/§4/§5）。一条 WS 连接承载三条逻辑流——`session/follow`（按会话
//! 的事件流，切换 = cancel+reopen）、`$events`（转发事件 + 审批/问答
//! waterfall）、`session/control`（队列快照）——全部翻译进既有
//! [`DshFrame`] 词汇（TUI 零适配裁定，计划 §0 裁定 2）。
//!
//! 线程模型：reader（帧装配 + ping 应答 + 翻译分发）与 writer（命令
//! 通道 → masked 上行帧）各一条，共享 TcpStream 两半。代际纪律同旧
//! 泵（INV-D3'/审计 P2-2）：`epoch != generation` 即静默退役。
//!
//! INV-D5 兼容：follow 快照先发 `Subscribed{last_seq: cursor}` 锚，
//! 快照 records 随后以 SessionEvent 形态到达——seq ≤ 锚的事件由 App
//! 的间隙检测按陈旧丢弃（与旧 mux 基线重放同一语义）。

use crate::dsh::backend::DshEvent;
use crate::dsh::frames::{
    AssistantStream, AssistantStreamAttempt, DshFrame, canonicalize_wire_event,
};
use crate::dsh::ws::{self, FrameAssembler, WsMessage};
use crate::session::event::SessionEvent;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel};
use std::time::{Duration, Instant};

/// 0.2.0 宿主每 2 秒 ping，连续两次未获 pong 会终止连接。
/// 客户端给四个周期的余量，以便识别只剩 TCP 外壳的半开连接。
const HEARTBEAT_SILENCE_LIMIT: Duration = Duration::from_secs(8);

/// mux 逻辑流的稳定标识（同一连接内不复用活跃 id）。
const STREAM_FOLLOW: &str = "follow";
const STREAM_EVENTS: &str = "events";
const STREAM_CONTROL: &str = "control";
const STREAM_WORKSPACE: &str = "workspace";
const STREAM_ACCOUNT: &str = "account";
const STREAM_MCP: &str = "mcp";

/// 连接内的 follow 身份。取消只发出请求，不意味着服务端已释放 ID。
/// writer 独占换代；reader 在同一锁下选择路由，旧流不能污染新锚。
struct FollowState {
    id: String,
    session: Option<String>,
    serial: u64,
    cursor: Option<i64>,
    cursor_reply: Option<Sender<Result<i64, String>>>,
    closed: bool,
}

impl FollowState {
    fn new(session: Option<&str>) -> Self {
        Self {
            id: STREAM_FOLLOW.into(),
            session: session.map(str::to_owned),
            serial: 0,
            cursor: None,
            cursor_reply: None,
            closed: false,
        }
    }
}

/// writer 线程的命令面。
pub(crate) struct MuxCommand {
    /// 切换 follow 目标：取消现流 → 开新流（快照重放 + 新锚）。
    session: String,
    reply: Option<Sender<Result<i64, String>>>,
}

enum WriterCommand {
    Follow(MuxCommand),
    Job(Vec<u8>),
}

/// 连接控制器：命令通道 + `$events` ready 帧学到的 clientId（Respond
/// 经 HTTP `$events/result` 回填时要带，research §5）。
#[derive(Clone)]
pub(crate) struct MuxController {
    commands: Sender<WriterCommand>,
    pub(crate) client_id: Arc<Mutex<Option<String>>>,
}

impl std::fmt::Debug for MuxController {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MuxController")
            .finish_non_exhaustive()
    }
}

impl MuxController {
    #[cfg(test)]
    pub(crate) fn follow(&self, session: &str) {
        let _ = self.commands.send(WriterCommand::Follow(MuxCommand {
            session: session.to_owned(),
            reply: None,
        }));
    }

    pub(crate) fn open_job(&self, stream: super::jobs::Stream<'_>) -> Option<JobStream> {
        let id = format!("job-{}", uuid::Uuid::new_v4());
        let (endpoint, args) = stream.open();
        self.commands
            .send(WriterCommand::Job(open_message(&id, endpoint, &args)))
            .ok()?;
        Some(JobStream {
            id,
            commands: self.commands.clone(),
        })
    }

    /// History 必须锚定到 follow 已观察到的持久游标；-1 只代表空会话。
    /// 由 writer 顺序处理请求，不能在命令尚未执行时读取旧会话的游标。
    pub(crate) fn history_cursor(&self, session: &str) -> Result<i64, String> {
        let (tx, rx) = channel();
        self.commands
            .send(WriterCommand::Follow(MuxCommand {
                session: session.to_owned(),
                reply: Some(tx),
            }))
            .map_err(|_| "mux writer closed before history snapshot".to_owned())?;
        rx.recv_timeout(Duration::from_secs(30))
            .map_err(|error| format!("cannot obtain history snapshot cursor: {error}"))?
    }
}

pub(crate) struct JobStream {
    pub(crate) id: String,
    commands: Sender<WriterCommand>,
}

impl Drop for JobStream {
    fn drop(&mut self) {
        let _ = self
            .commands
            .send(WriterCommand::Job(cancel_message(&self.id)));
    }
}

/// 打开一条 Typert mux 连接（握手带 Cookie）并起 reader/writer 双泵。
/// `session = Some` 时随连接开 follow。失败 = 连接期错误（App 按
/// LinkDown 处置，由调用方转换）。
pub(crate) fn open(
    port: u16,
    cookie: &str,
    session: Option<&str>,
    events: std::sync::mpsc::SyncSender<DshEvent>,
    generation: u64,
    epoch: &Arc<AtomicU64>,
) -> Result<MuxController, String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .map_err(|error| format!("cannot connect /api/remote.mux: {error}"))?;
    // 握手期用宽超时：Windows runner 满载下服务端首包可晚于紧超时
    // （v1.3.0 CI 病历：250ms 握手读超时 → mux::open 失败）。握手完成
    // 后再收紧到 250ms——读循环靠它轮询醒检代际。
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|error| format!("mux read timeout: {error}"))?;
    let host = format!("127.0.0.1:{port}");
    handshake(&mut stream, &host, cookie)?;
    stream
        .set_read_timeout(Some(Duration::from_millis(250)))
        .map_err(|error| format!("mux read timeout: {error}"))?;
    let writer = stream
        .try_clone()
        .map_err(|error| format!("cannot clone the mux socket: {error}"))?;
    let writer = Arc::new(Mutex::new(writer));
    let follow = Arc::new(Mutex::new(FollowState::new(session)));

    let client_id = Arc::new(Mutex::new(None));
    let (command_tx, command_rx) = channel::<WriterCommand>();

    // 连接期开流：$events + control 恒开；follow 按初始会话。
    let mut opens = vec![
        open_message(STREAM_EVENTS, "$events", &json!({"args": {}})),
        open_message(STREAM_CONTROL, "session/control", &json!({"args": {}})),
        open_message(STREAM_WORKSPACE, "workspace/follow", &json!({"args": {}})),
        open_message(STREAM_ACCOUNT, "account/watch", &json!({"args": {}})),
        open_message(STREAM_MCP, "mcpManager/watch", &json!({"args": {}})),
    ];
    if let Some(session) = session {
        opens.push(open_message(
            STREAM_FOLLOW,
            "session/follow",
            &follow_payload(session),
        ));
    }
    for open in opens {
        write_frame(&writer, &open)?;
    }

    // writer 泵：命令 → 上行帧。
    spawn_writer(Arc::clone(&writer), command_rx, Arc::clone(&follow));

    // reader 泵。
    let events_for_reader = events.clone();
    let epoch = Arc::clone(epoch);
    let client_id_for_reader = Arc::clone(&client_id);
    std::thread::spawn(move || {
        run_reader(
            stream,
            events_for_reader,
            generation,
            epoch,
            client_id_for_reader,
            Arc::clone(&follow),
            writer,
        );
        let mut active = follow.lock().unwrap_or_else(|error| error.into_inner());
        active.closed = true;
        active.cursor = None;
        if let Some(reply) = active.cursor_reply.take() {
            let _ = reply.send(Err("mux closed before history snapshot".into()));
        }
    });

    Ok(MuxController {
        commands: command_tx,
        client_id,
    })
}

/// follow 载荷：maxMessages=1（快照最小化——历史装载走 session/events
/// 的 HTTP 路径，快照只作 Subscribed 锚 + 尾部对齐）。
fn follow_payload(session: &str) -> Value {
    // S4 实证：follow(request, signal) 的 args 字段名 = `request`。
    json!({
        "args": {
            "request": {
                "address": {"kind": "session", "sessionId": session},
                "maxMessages": 1,
                "assistantStream": true,
            }
        }
    })
}

fn open_message(stream_id: &str, endpoint: &str, payload: &Value) -> Vec<u8> {
    ws::encode_client_text(
        &json!({
            "type": "open",
            "streamId": stream_id,
            "endpoint": endpoint,
            "payload": payload,
        })
        .to_string(),
    )
}

fn cancel_message(stream_id: &str) -> Vec<u8> {
    ws::encode_client_text(&json!({"type": "cancel", "streamId": stream_id}).to_string())
}

fn write_frame(writer: &Mutex<TcpStream>, frame: &[u8]) -> Result<(), String> {
    writer
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .write_all(frame)
        .map_err(|error| format!("cannot write a mux frame: {error}"))
}

fn spawn_writer(
    writer: Arc<Mutex<TcpStream>>,
    commands: Receiver<WriterCommand>,
    follow: Arc<Mutex<FollowState>>,
) {
    std::thread::spawn(move || {
        while let Ok(command) = commands.recv() {
            let MuxCommand { session, reply } = match command {
                WriterCommand::Follow(command) => command,
                WriterCommand::Job(frame) => {
                    if write_frame(&writer, &frame).is_err() {
                        let _ = writer
                            .lock()
                            .unwrap_or_else(|error| error.into_inner())
                            .shutdown(std::net::Shutdown::Both);
                        return;
                    }
                    continue;
                }
            };
            let mut active = follow.lock().unwrap_or_else(|error| error.into_inner());
            if active.closed {
                if let Some(reply) = reply {
                    let _ = reply.send(Err("mux is closed".into()));
                }
                continue;
            }
            if active.session.as_deref() != Some(&session) {
                active.cursor = None;
                if let Some(pending) = active.cursor_reply.take() {
                    let _ =
                        pending.send(Err("follow target changed before history snapshot".into()));
                }
            }
            if let Some(reply) = reply {
                if let Some(cursor) = active.cursor {
                    let _ = reply.send(Ok(cursor));
                } else if let Some(pending) = active.cursor_reply.replace(reply) {
                    let _ = pending.send(Err("history snapshot request superseded".into()));
                }
            }
            if active.session.as_deref() == Some(&session) {
                continue;
            }
            let previous = active.session.as_ref().map(|_| active.id.clone());
            let Some(serial) = active.serial.checked_add(1) else {
                let _ = writer
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .shutdown(std::net::Shutdown::Both);
                return;
            };
            active.serial = serial;
            active.id = format!("follow-{serial}");
            active.session = Some(session.clone());
            let frame = open_message(&active.id, "session/follow", &follow_payload(&session));
            let result = previous
                .map_or(Ok(()), |id| write_frame(&writer, &cancel_message(&id)))
                .and_then(|()| write_frame(&writer, &frame));
            if result.is_err() {
                // 唤醒 reader，以现有 LinkDown 路径恢复整条连接。
                let _ = writer
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .shutdown(std::net::Shutdown::Both);
                return;
            }
        }
    });
}

/// WS 升级握手（带 Cookie）。复用 ws.rs 的 Accept 验证原语。
fn handshake(stream: &mut TcpStream, host: &str, cookie: &str) -> Result<(), String> {
    let key = ws::base64_encode(&ws::uuid_key_bytes());
    let request = format!(
        "GET /api/remote.mux HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\n\
         Sec-WebSocket-Version: 13\r\nCookie: {cookie}\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|error| format!("cannot send the mux handshake: {error}"))?;
    let mut header = Vec::new();
    let mut byte = [0u8; 1];
    while !header.ends_with(b"\r\n\r\n") {
        match stream.read(&mut byte) {
            Ok(0) => return Err("connection closed during the mux handshake".to_owned()),
            Ok(_) => {
                header.push(byte[0]);
                if header.len() > 64 * 1024 {
                    return Err("mux handshake response too large".to_owned());
                }
            }
            Err(error) => return Err(format!("cannot read the mux handshake: {error}")),
        }
    }
    let text = String::from_utf8_lossy(&header).into_owned();
    ws::verify_handshake(&text, &key)
}

/// reader 主循环：装配帧 → ping 应答 / 翻译分发 / 代际退役。
fn run_reader(
    mut stream: TcpStream,
    events: std::sync::mpsc::SyncSender<DshEvent>,
    generation: u64,
    epoch: Arc<AtomicU64>,
    client_id: Arc<Mutex<Option<String>>>,
    follow: Arc<Mutex<FollowState>>,
    pong_writer: Arc<Mutex<TcpStream>>,
) {
    let mut assembler = FrameAssembler::new();
    // 在途 waterfall 的种类（cancel 帧到达时按 eventId 还原对应卡）。
    let mut pending: PendingWaterfalls = std::collections::HashMap::new();
    let mut buffer = [0u8; 16 * 1024];
    let mut last_host_frame = Instant::now();
    loop {
        if epoch.load(Ordering::SeqCst) != generation {
            return; // 旧代际退役（不发 LinkDown——新流接管）。
        }
        let read = match read_with_heartbeat(&mut stream, &mut buffer, &last_host_frame) {
            Ok(Some(read)) => read,
            Ok(None) => continue,
            Err(reason) => {
                let _ = events.send(DshEvent::LinkDown { generation, reason });
                return;
            }
        };
        let messages = match assembler.push(&buffer[..read]) {
            Ok(messages) => messages,
            Err(error) => {
                let _ = events.send(DshEvent::LinkDown {
                    generation,
                    reason: format!("mux protocol error: {error}"),
                });
                return;
            }
        };
        if !messages.is_empty() {
            last_host_frame = Instant::now();
        }
        for message in messages {
            match message {
                WsMessage::Text(text) => {
                    let frames = {
                        let mut active = follow.lock().unwrap_or_else(|error| error.into_inner());
                        // event 可能先于 snapshot 到达，不得沿用上一会话身份。
                        let mut follow_session = active.session.clone().unwrap_or_default();
                        let frames = translate_mux_text(
                            &text,
                            &mut follow_session,
                            &mut pending,
                            &client_id,
                            active.session.as_ref().map(|_| active.id.as_str()),
                        );
                        for frame in &frames {
                            let cursor = match frame {
                                DshFrame::Subscribed {
                                    session_id,
                                    last_seq,
                                } if Some(session_id) == active.session.as_ref() => Some(*last_seq),
                                DshFrame::SessionEvent { session_id, event }
                                    if Some(session_id) == active.session.as_ref()
                                        && event.event_type != "assistant/chunk" =>
                                {
                                    i64::try_from(event.seq).ok()
                                }
                                _ => None,
                            };
                            if let Some(cursor) = cursor {
                                active.cursor =
                                    Some(active.cursor.map_or(cursor, |old| old.max(cursor)));
                            }
                        }
                        if let Some(cursor) = active.cursor
                            && let Some(reply) = active.cursor_reply.take()
                        {
                            let _ = reply.send(Ok(cursor));
                        }
                        frames
                    };
                    if !forward_mux_frames(frames, &events, generation, &pong_writer) {
                        return;
                    }
                }
                WsMessage::Ping(payload) => {
                    if write_frame(&pong_writer, &ws::encode_client_pong(&payload)).is_err() {
                        let _ = events.send(DshEvent::LinkDown {
                            generation,
                            reason: "cannot answer a mux heartbeat".to_owned(),
                        });
                        return;
                    }
                }
                WsMessage::Closed(reason) | WsMessage::Failed(reason) => {
                    let _ = events.send(DshEvent::LinkDown { generation, reason });
                    return;
                }
            }
        }
    }
}

/// 将一批翻译帧按序交给前端；不可恢复错误终止该物理连接，但不再
/// 额外发 LinkDown（否则会把前端刚停止的重连重新武装）。
fn forward_mux_frames(
    frames: Vec<DshFrame>,
    events: &SyncSender<DshEvent>,
    generation: u64,
    writer: &Mutex<TcpStream>,
) -> bool {
    let terminal = frames.iter().any(|frame| {
        matches!(
            frame,
            DshFrame::StreamError {
                retryable: false,
                ..
            }
        )
    });
    for frame in frames {
        if events.send(DshEvent::Frame { generation, frame }).is_err() {
            return false;
        }
    }
    if terminal {
        let _ = writer
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .shutdown(std::net::Shutdown::Both);
    }
    !terminal
}

/// 250ms 代际轮询窗中区分正常空读、半开心跳与真实读错误。
fn read_with_heartbeat(
    stream: &mut TcpStream,
    buffer: &mut [u8],
    last_host_frame: &Instant,
) -> Result<Option<usize>, String> {
    if last_host_frame.elapsed() >= HEARTBEAT_SILENCE_LIMIT {
        return Err("mux heartbeat timeout".to_owned());
    }
    match stream.read(buffer) {
        Ok(0) => Err("mux connection closed by the host".to_owned()),
        Ok(read) => Ok(Some(read)),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) =>
        {
            if last_host_frame.elapsed() >= HEARTBEAT_SILENCE_LIMIT {
                Err("mux heartbeat timeout".to_owned())
            } else {
                Ok(None)
            }
        }
        Err(error) => Err(format!("mux read failed: {error}")),
    }
}

/// 一条 mux 文本消息 → 若干 DshFrame（外层 open/cancel 不下行；item/
/// error/end 按 streamId 路由）。纯翻译核心，单测直攻。
fn translate_mux_text(
    text: &str,
    follow_session: &mut String,
    pending: &mut PendingWaterfalls,
    client_id: &Arc<Mutex<Option<String>>>,
    active_follow: Option<&str>,
) -> Vec<DshFrame> {
    let value: Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(error) => {
            return vec![DshFrame::StreamError {
                message: format!("malformed mux frame: {error}"),
                retryable: false,
            }];
        }
    };
    let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
    let stream_id = value
        .get("streamId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if stream_id
        .strip_prefix("job-")
        .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
    {
        return vec![DshFrame::Job {
            stream: stream_id.into(),
            frame: super::jobs::translate(kind, &value),
        }];
    }
    if !matches!(
        stream_id,
        STREAM_EVENTS | STREAM_CONTROL | STREAM_WORKSPACE | STREAM_ACCOUNT | STREAM_MCP
    ) && active_follow != Some(stream_id)
    {
        return Vec::new(); // 包括已取消流的迟到 item/error/end。
    }
    match kind {
        "item" => {
            let item = value.get("value").cloned().unwrap_or(Value::Null);
            match stream_id {
                STREAM_EVENTS => translate_events_item(&item, pending, client_id),
                STREAM_CONTROL => translate_control_item(&item),
                STREAM_WORKSPACE => serde_json::from_value(item)
                    .ok()
                    .map(DshFrame::Workspace)
                    .into_iter()
                    .collect(),
                STREAM_ACCOUNT => serde_json::from_value(item["state"].clone())
                    .ok()
                    .map(DshFrame::Account)
                    .into_iter()
                    .collect(),
                STREAM_MCP => vec![DshFrame::Mcp(super::mcp::stream_item(item))],
                _ => translate_follow_item(&item, follow_session),
            }
        }
        "error" if stream_id == STREAM_MCP => vec![DshFrame::Mcp(super::mcp::stream_error(
            value.pointer("/error/code").and_then(Value::as_str),
        ))],
        "end" if stream_id == STREAM_MCP => vec![DshFrame::Mcp(super::mcp::Frame::Ended)],
        "error" if matches!(stream_id, STREAM_WORKSPACE | STREAM_ACCOUNT) => Vec::new(),
        "error" => vec![stream_error(stream_id, &value)],
        "end" => Vec::new(),
        other => vec![DshFrame::Unknown {
            method: format!("mux.{other}"),
        }],
    }
}

/// 0.2.0 的 Gateway 错误按恢复责任分类。仅明确的宿主服务/上下文
/// 暂不可用可在新代际重试；包括 invocation-unavailable（真实宿主对
/// 不存在端点实测）的其余错误，重连不会令请求变得有效。
fn stream_error(stream_id: &str, value: &Value) -> DshFrame {
    let code = value
        .pointer("/error/code")
        .and_then(Value::as_str)
        .unwrap_or("gateway/protocol");
    let message = value
        .pointer("/error/message")
        .and_then(Value::as_str)
        .unwrap_or("remote stream failed");
    let (category, retryable) = match code {
        "gateway/context-unavailable" | "gateway/service-unavailable" => ("transient", true),
        "gateway/context-not-found" | "gateway/lookup-not-found" | "gateway/cancelled" => {
            ("request", false)
        }
        code if code.starts_with("session/") => ("request", false),
        _ => ("protocol", false),
    };
    DshFrame::StreamError {
        message: format!("{stream_id} {code} ({category}): {message}"),
        retryable,
    }
}

/// Follow 提供快照、会话事件和助手增量。
fn translate_follow_item(item: &Value, follow_session: &mut String) -> Vec<DshFrame> {
    let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
    match kind {
        "snapshot" => {
            let session = item
                .pointer("/header/id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            *follow_session = session.clone();
            let cursor = item.get("cursor").and_then(Value::as_i64).unwrap_or(-1);
            let mut frames = vec![DshFrame::Subscribed {
                session_id: session,
                last_seq: cursor,
            }];
            // 快照 records 以事件形态重放：seq ≤ cursor 由 App 间隙检
            // 测按陈旧丢弃（INV-D5 语义）。
            if let Some(records) = item.get("records").and_then(Value::as_array) {
                for record in records {
                    if let Some(frame) = record_event_frame(record, follow_session) {
                        frames.push(frame);
                    }
                }
            }
            if let Some(attempt) = item.pointer("/assistantStream/activeAttempt") {
                frames.push(assistant_baseline(follow_session, attempt));
            }
            if let Some(projections) = item.get("projections") {
                frames.push(projection_baseline(follow_session, projections));
            }
            frames
        }
        // Audit IDs pair journal events. Only the $events cancellation
        // carries the delivery ID that can close another client's dialog.
        "event" => record_event_frame(item, follow_session)
            .into_iter()
            .collect(),
        "assistant-stream" => match serde_json::from_value(item["frame"].clone()) {
            Ok(frame) => vec![DshFrame::AssistantStream {
                session_id: follow_session.clone(),
                frame,
            }],
            Err(error) => vec![DshFrame::StreamError {
                message: format!("invalid DSH assistant stream frame: {error}"),
                retryable: false,
            }],
        },
        _ => Vec::new(),
    }
}

fn assistant_baseline(session: &str, attempt: &Value) -> DshFrame {
    let decoded = serde_json::from_value::<AssistantStreamAttempt>(attempt.clone())
        .map_err(|error| error.to_string())
        .and_then(|attempt| {
            let chunks = crate::session::decode_assistant_stream(&attempt.stream)?;
            if chunks.len() as u64 != attempt.next_index {
                return Err("assistant stream prefix length does not match nextIndex".into());
            }
            Ok(AssistantStream::Snapshot {
                attempt_id: attempt.attempt_id,
                next_index: attempt.next_index,
                chunks,
            })
        });
    match decoded {
        Ok(frame) => DshFrame::AssistantStream {
            session_id: session.to_owned(),
            frame,
        },
        Err(error) => DshFrame::StreamError {
            message: format!("invalid DSH assistant baseline: {error}"),
            retryable: false,
        },
    }
}

/// `{type:'event', event}` → SessionEvent 帧（serde 同形，B8 已证）。
fn record_event_frame(record: &Value, follow_session: &str) -> Option<DshFrame> {
    let mut event = record.get("event")?.clone();
    canonicalize_wire_event(&mut event);
    let parsed: SessionEvent = serde_json::from_value(event).ok()?;
    Some(DshFrame::SessionEvent {
        session_id: follow_session.to_owned(),
        event: parsed,
    })
}

type PendingWaterfalls = std::collections::HashMap<String, (&'static str, String)>;

/// $events item：ready / emit / waterfall / cancel。
fn translate_events_item(
    item: &Value,
    pending: &mut PendingWaterfalls,
    client_id: &Arc<Mutex<Option<String>>>,
) -> Vec<DshFrame> {
    let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
    match kind {
        "ready" => {
            if let Some(id) = item.get("clientId").and_then(Value::as_str) {
                *client_id.lock().unwrap_or_else(|e| e.into_inner()) = Some(id.to_owned());
            }
            Vec::new()
        }
        "emit" => translate_emit(item),
        "waterfall" => {
            let event = item
                .get("event")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let event_id = item
                .get("eventId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let session = item
                .get("agentId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let request = item.get("request").cloned().unwrap_or(Value::Null);
            match event {
                // agentId ≡ sessionId（session-controller client 的
                // context adapter 直按 sessionId resolve，research §7）。
                "approval/request" => {
                    pending.insert(event_id.clone(), ("approval", session.clone()));
                    vec![DshFrame::ApprovalRequested {
                        rpc_id: event_id.clone(),
                        session_id: session,
                        approval_id: event_id,
                        tool_name: request
                            .get("toolName")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        call_id: request
                            .get("callId")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        reason: request
                            .get("reason")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                    }]
                }
                "user-questions/request" => {
                    pending.insert(event_id.clone(), ("question", session.clone()));
                    vec![DshFrame::QuestionRequested {
                        rpc_id: event_id,
                        session_id: session,
                        questions: request.get("questions").cloned().unwrap_or(Value::Null),
                        wait: request
                            .get("wait")
                            .and_then(|wait| {
                                serde_json::from_value::<super::questions::Wait>(wait.clone()).ok()
                            })
                            .filter(|wait| !wait.call_id.is_empty()),
                    }]
                }
                other => vec![DshFrame::Unknown {
                    method: format!("waterfall.{other}"),
                }],
            }
        }
        "cancel" => {
            let event_id = item
                .get("eventId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            match pending.remove(&event_id) {
                Some(("approval", session_id)) => vec![DshFrame::ApprovalResolved {
                    session_id,
                    approval_id: event_id,
                    outcome: "cancelled".to_owned(),
                }],
                Some(("question", session_id)) => vec![DshFrame::QuestionResolved {
                    session_id,
                    rpc_id: event_id,
                    outcome: Value::Null,
                }],
                _ => Vec::new(),
            }
        }
        other => vec![DshFrame::Unknown {
            method: format!("$events.{other}"),
        }],
    }
}

/// emit 族 → 列表/运行态帧；S3 不消费的 emit 静默丢弃（llm/settings
/// 等刷新面记计划 §S4）。
fn translate_emit(item: &Value) -> Vec<DshFrame> {
    let event = item.get("event").and_then(Value::as_str).unwrap_or("");
    let args = item.get("args").and_then(Value::as_array);
    let arg = args
        .and_then(|args| args.first())
        .cloned()
        .unwrap_or(Value::Null);
    match event {
        "api-session/added" => {
            vec![DshFrame::SessionAdded {
                session_id: arg
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            }]
        }
        "api-session/removed" => {
            vec![DshFrame::SessionRemoved {
                session_id: arg.as_str().unwrap_or_default().to_owned(),
            }]
        }
        "api-session/status" => {
            let mut args = item
                .get("args")
                .and_then(Value::as_array)
                .into_iter()
                .flatten();
            let session = args.next().and_then(Value::as_str).unwrap_or_default();
            let running = args.next().and_then(Value::as_bool).unwrap_or(false);
            vec![DshFrame::SessionStatus {
                session_id: session.to_owned(),
                running,
            }]
        }
        _ => Vec::new(),
    }
}

fn translate_control_item(item: &Value) -> Vec<DshFrame> {
    match item.get("type").and_then(Value::as_str).unwrap_or("") {
        "baseline" => item["value"]["projections"]
            .as_object()
            .map(|sessions| {
                sessions
                    .iter()
                    .map(|(session, baseline)| projection_baseline(session, baseline))
                    .collect()
            })
            .unwrap_or_else(|| vec![invalid_projection()]),
        "projection" => {
            let (Some(session), Some(seq), Ok(changes)) = (
                item["sessionId"].as_str(),
                item["seq"].as_i64(),
                serde_json::from_value(item["changes"].clone()),
            ) else {
                return vec![invalid_projection()];
            };
            vec![DshFrame::ProjectionChanges {
                session_id: session.to_owned(),
                seq,
                changes,
            }]
        }
        "queue" => vec![DshFrame::Queue {
            session_id: item
                .get("sessionId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            items: item
                .get("items")
                .cloned()
                .unwrap_or(Value::Array(Vec::new())),
        }],
        _ => Vec::new(),
    }
}

fn projection_baseline(session: &str, value: &Value) -> DshFrame {
    serde_json::from_value(value.clone())
        .map(|baseline| DshFrame::ProjectionBaseline {
            session_id: session.to_owned(),
            baseline,
        })
        .unwrap_or_else(|_| invalid_projection())
}

fn invalid_projection() -> DshFrame {
    DshFrame::StreamError {
        message: "invalid DSH session projection frame".into(),
        retryable: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn follow_switches_never_reuse_ids_even_when_returning_to_a_session() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let writer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let (tx, rx) = channel();
        let state = Arc::new(Mutex::new(FollowState::new(None)));
        spawn_writer(Arc::new(Mutex::new(writer)), rx, Arc::clone(&state));
        for session in ["a", "a", "b", "a"] {
            tx.send(WriterCommand::Follow(MuxCommand {
                session: session.into(),
                reply: None,
            }))
            .unwrap();
        }
        drop(tx); // EOF is the barrier: all commands have been processed.
        let mut bytes = Vec::new();
        peer.read_to_end(&mut bytes).unwrap();
        let messages = FrameAssembler::new().push(&bytes).unwrap();
        let frames: Vec<Value> = messages
            .into_iter()
            .map(|message| {
                let WsMessage::Text(text) = message else {
                    panic!("expected text")
                };
                serde_json::from_str(&text).unwrap()
            })
            .collect();
        assert_eq!(
            frames.len(),
            5,
            "open a, cancel a, open b, cancel b, open a"
        );
        let mut ids = std::collections::HashSet::new();
        for index in [0, 2, 4] {
            assert_eq!(frames[index]["type"], "open");
            assert!(
                ids.insert(frames[index]["streamId"].clone().to_string()),
                "old streams may still be cancelling"
            );
        }
        for index in [1, 3] {
            assert_eq!(frames[index]["type"], "cancel");
            assert_eq!(frames[index]["streamId"], frames[index - 1]["streamId"]);
        }
        assert_eq!(
            state.lock().unwrap().id,
            frames[4]["streamId"].as_str().unwrap()
        );
    }

    #[test]
    fn retired_follow_items_and_errors_cannot_change_the_current_session() {
        let mut session = "new".to_owned();
        let mut pending = std::collections::HashMap::new();
        let client_id = Arc::new(Mutex::new(None));
        for id in ["follow", "follow-1"] {
            for value in [
                json!({"type":"item", "streamId":id, "value":{"type":"snapshot", "header":{"id":"old"}, "cursor":9}}),
                json!({"type":"item", "streamId":id, "value":{"type":"event", "event":{"type":"approval/decided", "seq":7, "time":2, "data":{"approvalId":"old-approval", "outcome":"allowed-once"}}}}),
                json!({"type":"error", "streamId":id, "error":{"message":"cancelled"}}),
                json!({"type":"end", "streamId":id}),
            ] {
                assert!(
                    translate_mux_text(
                        &value.to_string(),
                        &mut session,
                        &mut pending,
                        &client_id,
                        Some("follow-2")
                    )
                    .is_empty()
                );
                assert_eq!(session, "new");
            }
        }
        let current = mux_item(
            "follow-2",
            json!({"type":"snapshot", "header":{"id":"new"}, "cursor":12}),
        );
        assert!(
            matches!(&translate_mux_text(&current, &mut session, &mut pending, &client_id, Some("follow-2"))[0], DshFrame::Subscribed { session_id, last_seq:12 } if session_id == "new")
        );
        for id in ["follow-2", "events", "control"] {
            let error = json!({"type":"error", "streamId":id, "error":{"message":"real failure"}});
            assert!(matches!(
                &translate_mux_text(
                    &error.to_string(),
                    &mut session,
                    &mut pending,
                    &client_id,
                    Some("follow-2")
                )[0],
                DshFrame::StreamError { .. }
            ));
        }
    }

    fn frames(text: &str) -> Vec<DshFrame> {
        let mut follow_session = String::new();
        let mut pending = std::collections::HashMap::new();
        let client_id = Arc::new(Mutex::new(None));
        translate_mux_text(
            text,
            &mut follow_session,
            &mut pending,
            &client_id,
            Some(STREAM_FOLLOW),
        )
    }

    /// follow 快照：Subscribed 锚（cursor）+ records 事件重放。
    #[test]
    fn follow_snapshot_yields_the_subscribed_anchor_and_replays_records() {
        let item = json!({
            "type": "item",
            "streamId": "follow",
            "value": {
                "type": "snapshot",
                "header": {"id": "session-9", "version": 0},
                "cursor": 41,
                "records": [
                    {"type": "event", "event": {
                        "type": "user/message", "seq": 40, "time": 1,
                        "data": {"content": [{"type": "text", "text": "hi"}], "source": {"kind": "user"}}
                    }}
                ],
                "hasMore": false,
                "projections": {}
            }
        });
        let frames = frames(&item.to_string());
        assert!(
            matches!(&frames[0], DshFrame::Subscribed { session_id, last_seq: 41 } if session_id == "session-9")
        );
        assert!(matches!(&frames[1], DshFrame::SessionEvent { event, .. } if event.seq == 40));
    }

    #[test]
    fn approval_audit_event_keeps_its_journal_identity() {
        let item = json!({
            "type": "item",
            "streamId": "follow",
            "value": {"type": "event", "event": {
                "type": "approval/decided", "seq": 7, "time": 2,
                "data": {"id": "journal-approval", "outcome": "allowed-once"}
            }}
        });
        let frames = frames(&item.to_string());
        assert!(matches!(
            frames.as_slice(),
            [DshFrame::SessionEvent { event, .. }]
                if event.event_type == "approval/decided"
                    && event.data["id"] == "journal-approval"
        ));
    }

    /// 0.2.0/V4 follow 使用 wire 的 startSeq/endSeq；实时流与分页
    /// 必须得到同一个逻辑 replace 操作，不能静默丢弃事件。
    #[test]
    fn follow_v4_replace_event_is_canonicalized_before_decoding() {
        let item = json!({"type":"item", "streamId":"follow", "value": {
            "type":"event", "event": {
                "type":"developer/message", "seq": 4, "time": 2,
                "surfaceOp":{"op":"replace", "startSeq":2, "endSeq":3},
                "sourceEventSeqs":[2,3],
                "data":{"content":[{"type":"text", "text":"summary"}]}
            }
        }});
        let frames = frames(&item.to_string());
        assert!(matches!(&frames[..], [DshFrame::SessionEvent { event, .. }]
            if event.event_type == "developer/message"
                && event.surface_op == Some(crate::session::event::SurfaceOp::Replace { start: 2, end: 3 })));
    }

    /// $events：ready 学 clientId；waterfall → ApprovalRequested
    /// （agentId ≡ sessionId）；cancel → 按 pending 种类还原。
    #[test]
    fn events_waterfall_reads_native_question_items() {
        let questions = json!([{"id": "first", "question": "Which option?"}]);
        let item = json!({"type":"item", "streamId":"events", "value":{
            "type":"waterfall", "event":"user-questions/request",
            "eventId":"ev-questions", "agentId":"session-9",
            "request":{"questions":questions, "wait":{"callId":"call-9", "timed":true}}
        }});
        assert!(matches!(
            frames(&item.to_string()).as_slice(),
            [DshFrame::QuestionRequested { rpc_id, session_id, questions: received, wait: Some(wait) }]
                if rpc_id == "ev-questions" && session_id == "session-9" && received == &questions
                    && wait.call_id == "call-9" && wait.timed
        ));
    }

    #[test]
    fn events_waterfall_approval_round_trip() {
        let client_id = Arc::new(Mutex::new(None));
        let mut pending = std::collections::HashMap::new();
        let mut follow_session = String::new();
        let ready = json!({"type": "item", "streamId": "events",
            "value": {"type": "ready", "clientId": "client-7", "host": {"home": "/h"}}});
        assert!(
            translate_mux_text(
                &ready.to_string(),
                &mut follow_session,
                &mut pending,
                &client_id,
                Some(STREAM_FOLLOW)
            )
            .is_empty()
        );
        assert_eq!(
            *client_id.lock().unwrap_or_else(|e| e.into_inner()),
            Some("client-7".to_owned())
        );

        let waterfall = json!({"type": "item", "streamId": "events", "value": {
            "type": "waterfall", "event": "approval/request",
            "eventId": "ev-1", "agentId": "session-9",
            "request": {"toolName": "run_command", "callId": "c-1", "reason": "side effect"}
        }});
        let frames = translate_mux_text(
            &waterfall.to_string(),
            &mut follow_session,
            &mut pending,
            &client_id,
            Some(STREAM_FOLLOW),
        );
        assert!(matches!(&frames[0], DshFrame::ApprovalRequested {
            rpc_id, session_id, tool_name, call_id, ..
        } if rpc_id == "ev-1" && session_id == "session-9"
            && tool_name == "run_command" && call_id.as_deref() == Some("c-1")));

        let cancel = json!({"type": "item", "streamId": "events",
            "value": {"type": "cancel", "eventId": "ev-1"}});
        let frames = translate_mux_text(
            &cancel.to_string(),
            &mut follow_session,
            &mut pending,
            &client_id,
            Some(STREAM_FOLLOW),
        );
        assert!(
            matches!(&frames[0], DshFrame::ApprovalResolved { session_id, approval_id, outcome }
            if session_id == "session-9" && approval_id == "ev-1" && outcome == "cancelled")
        );
    }

    /// emit 族映射 + S3 丢弃面。
    #[test]
    fn emit_family_maps_and_unconsumed_emits_are_dropped() {
        let added = json!({"type": "item", "streamId": "events", "value": {
            "type": "emit", "event": "api-session/added",
            "args": [{"sessionId": "s-2", "updatedAt": 1, "running": false, "blank": false}]
        }});
        assert!(matches!(&frames(&added.to_string())[0],
            DshFrame::SessionAdded { session_id } if session_id == "s-2"));

        let status = json!({"type": "item", "streamId": "events", "value": {
            "type": "emit", "event": "api-session/status", "args": ["s-2", true]
        }});
        assert!(matches!(&frames(&status.to_string())[0],
            DshFrame::SessionStatus { session_id, running } if session_id == "s-2" && *running));

        let dropped = json!({"type": "item", "streamId": "events", "value": {
            "type": "emit", "event": "llm/adapters-updated", "args": []
        }});
        assert!(
            frames(&dropped.to_string()).is_empty(),
            "unconsumed emits drop"
        );
    }

    // ─── DV-9/S3 集成判别：手写 mux 假宿主 ──────────────────────────

    /// mux 假宿主：同端口承载 HTTP（token 交换 + `$events/result`）与
    /// WS 升级（`/api/remote.mux`）。脚本：ready → 快照+事件 → 审批
    /// waterfall；记录客户端上行帧与 result POST。
    struct MuxHost {
        port: u16,
        upstream: Arc<Mutex<Vec<String>>>,
        results: Arc<Mutex<Vec<Value>>>,
    }

    impl MuxHost {
        fn spawn() -> Self {
            use std::net::TcpListener;
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind mux host");
            let port = listener.local_addr().expect("addr").port();
            let upstream = Arc::new(Mutex::new(Vec::new()));
            let results = Arc::new(Mutex::new(Vec::new()));
            let host = Self {
                port,
                upstream: Arc::clone(&upstream),
                results: Arc::clone(&results),
            };
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(stream) = stream else { continue };
                    let upstream = Arc::clone(&upstream);
                    let results = Arc::clone(&results);
                    std::thread::spawn(move || {
                        serve_mux_client(stream, upstream, results);
                    });
                }
            });
            host
        }

        fn upstream_texts(&self) -> Vec<String> {
            self.upstream
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        }

        fn results(&self) -> Vec<Value> {
            self.results
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone()
        }
    }

    fn serve_mux_client(
        mut stream: TcpStream,
        upstream: Arc<Mutex<Vec<String>>>,
        results: Arc<Mutex<Vec<Value>>>,
    ) {
        use std::io::{Read as _, Write as _};
        let head = match read_complete_request(&mut stream) {
            Some(head) => head,
            None => return,
        };
        if head.starts_with("GET /?token=") {
            let ok = head.contains("token=good");
            let response = if ok {
                "HTTP/1.1 303 See Other\r\nLocation: /\r\nSet-Cookie: dsh-auth-t=v1.s; Path=/; HttpOnly\r\nContent-Length: 0\r\n\r\n"
            } else {
                "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n"
            };
            let _ = stream.write_all(response.as_bytes());
            return;
        }
        if head.starts_with("POST /api/session/events") {
            let body = head.split("\r\n\r\n").nth(1).unwrap_or_default();
            let mut rpc_id = "x".to_owned();
            let mut through_seq = -1;
            let mut before_seq = None;
            let mut target = String::new();
            if let Ok(envelope) = serde_json::from_str::<Value>(body) {
                through_seq = envelope["payload"]["args"]["request"]["throughSeq"]
                    .as_i64()
                    .unwrap_or(-1);
                before_seq = envelope["payload"]["args"]["request"]["beforeSeq"].as_u64();
                target = envelope["payload"]["args"]["request"]["address"]["sessionId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                if let Some(id) = envelope.get("rpcId").and_then(Value::as_str) {
                    rpc_id = id.to_owned();
                }
                upstream
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(format!("page:{}", envelope["payload"]));
            }
            let mut reply = json!({
                "type": "server-response", "rpcId": rpc_id,
                "result": {"ok": true, "value": {"records": [
                    {"type": "event", "event": {
                        "type": "user/message", "seq": 3, "time": 1, "surfaceOp": "append",
                        "data": {"content": [{"type": "text", "text": "page"}], "source": {"kind": "user"}}
                    }}
                ], "hasMore": false}}
            });
            if through_seq == -1 {
                reply["result"]["value"]["records"] = json!([]);
            } else if before_seq == Some(3) {
                reply["result"]["value"]["records"][0]["event"]["seq"] = json!(0);
                reply["result"]["value"]["records"][0]["event"]["data"]["content"][0]["text"] =
                    json!("earliest");
            } else {
                reply["result"]["value"]["hasMore"] = json!(true);
            }
            if target == "empty-page" {
                reply["result"]["value"]["records"] = json!([]);
                reply["result"]["value"]["hasMore"] = json!(true);
            }
            if target == "repeated-page" {
                reply["result"]["value"]["records"][0]["event"]["seq"] = json!(3);
                reply["result"]["value"]["hasMore"] = json!(true);
            }
            if target == "v3-shape-page" {
                // V3 宿主的规范信封（startSeq/endSeq）+ 一条普通 append。
                reply["result"]["value"]["records"] = json!([
                    {"type": "event", "event": {
                        "type": "user/message", "seq": 2, "time": 1, "surfaceOp": "append",
                        "data": {"content": [{"type": "text", "text": "before cut"}], "source": {"kind": "user"}}
                    }},
                    {"type": "event", "event": {
                        "type": "user/message", "seq": 3, "time": 2,
                        "surfaceOp": {"op": "replace", "startSeq": 2, "endSeq": 2},
                        "sourceEventSeqs": [2],
                        "data": {"content": [{"type": "text", "text": "summary"}], "source": {"kind": "plugin", "plugin": "compaction"}}
                    }}
                ]);
                reply["result"]["value"]["hasMore"] = json!(false);
            }
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                reply.to_string().len(),
                reply
            );
            let _ = stream.write_all(response.as_bytes());
            return;
        }
        if head.starts_with("POST /api/$events/result") {
            let body = head.split("\r\n\r\n").nth(1).unwrap_or_default();
            let mut rpc_id = "x".to_owned();
            if let Ok(envelope) = serde_json::from_str::<Value>(body) {
                if let Some(id) = envelope.get("rpcId").and_then(Value::as_str) {
                    rpc_id = id.to_owned();
                }
                results
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(envelope["payload"]["args"].clone());
            }
            let reply = json!({
                "type": "server-response", "rpcId": rpc_id,
                "result": {"ok": true, "value": {}}
            });
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                reply.to_string().len(),
                reply
            );
            let _ = stream.write_all(response.as_bytes());
            return;
        }
        if !head.starts_with("GET /api/remote.mux") {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
            return;
        }
        // F-C（S3 审计前置）：WS 升级同受会话 cookie 门禁（真实宿主
        // 在 upgrade 前过 requestRejection——含 cookie 校验）。剥掉
        // 握手 Cookie 的变异从此红。
        if !head
            .to_ascii_lowercase()
            .contains("cookie: dsh-auth-t=v1.s")
        {
            let _ = stream.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n");
            return;
        }
        // WS 升级：回显计算 Accept。
        let key = head
            .lines()
            .find_map(|line| {
                // base64 大小写敏感：只小写比较头名，值保持原样。
                if line.to_ascii_lowercase().starts_with("sec-websocket-key:") {
                    line.split_once(':')
                        .map(|(_, value)| value.trim().to_owned())
                } else {
                    None
                }
            })
            .unwrap_or_default();
        let accept = crate::dsh::ws::expected_accept(&key);
        let handshake = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        if stream.write_all(handshake.as_bytes()).is_err() {
            return;
        }
        // 脚本化下行：ready → follow 快照+事件 → 审批 waterfall。
        let script = [
            mux_item(
                "events",
                json!({"type": "ready", "clientId": "client-7", "host": {"home": "/h"}}),
            ),
            mux_item(
                "follow",
                json!({
                    "type": "snapshot", "header": {"id": "session-9", "version": 0},
                    "cursor": 10, "records": [], "hasMore": false
                }),
            ),
            mux_item(
                "follow",
                json!({"type": "event", "event": {
                    "type": "user/message", "seq": 11, "time": 1,
                    "data": {"content": [{"type": "text", "text": "hi"}], "source": {"kind": "user"}}
                }}),
            ),
            mux_item(
                "events",
                json!({
                    "type": "waterfall", "event": "approval/request",
                    "eventId": "ev-1", "agentId": "session-9",
                    "request": {"toolName": "run_command"}
                }),
            ),
        ];
        for text in script {
            let frame = server_text_frame(text.as_bytes());
            if stream.write_all(&frame).is_err() {
                return;
            }
        }
        // 读上行（masked 客户端帧）——记录文本。
        let mut assembler = FrameAssembler::new();
        // 取消后的 pump 故意保持未完成：真实 DSH 在 pump 的 finally
        // 之后才释放 ID，客户端不能依赖其完成时机。
        let mut active_ids = std::collections::HashSet::new();
        let mut previous_follow: Option<String> = None;
        let mut chunk = [0u8; 4096];
        loop {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => return,
                Ok(read) => {
                    let Ok(messages) = assembler.push(&chunk[..read]) else {
                        return;
                    };
                    for message in messages {
                        if let WsMessage::Text(text) = message {
                            let request: Value = serde_json::from_str(&text).unwrap();
                            upstream
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .push(text);
                            if request["type"] == "open" {
                                let id = request["streamId"].as_str().unwrap();
                                if !active_ids.insert(id.to_owned()) {
                                    let mut payload = 1008u16.to_be_bytes().to_vec();
                                    payload.extend_from_slice(b"invalid Remote stream request");
                                    let mut close = server_text_frame(&payload);
                                    close[0] = 0x88;
                                    let _ = stream.write_all(&close);
                                    return;
                                }
                                if request["endpoint"] == "session/follow" {
                                    let target = request["payload"]["args"]["request"]["address"]["sessionId"].as_str().unwrap();
                                    if target == "silent" {
                                        previous_follow = Some(id.to_owned());
                                        continue;
                                    }
                                    if let Some(old_id) = &previous_follow {
                                        let stale = json!({"type":"error", "streamId":old_id, "error":{"message":"late cancelled stream"}});
                                        let snapshot = mux_item(
                                            id,
                                            json!({"type":"snapshot", "header":{"id":target}, "cursor":if target == "empty" {-1} else {20}, "records":[]}),
                                        );
                                        for text in [stale.to_string(), snapshot] {
                                            if stream
                                                .write_all(&server_text_frame(text.as_bytes()))
                                                .is_err()
                                            {
                                                return;
                                            }
                                        }
                                    }
                                    previous_follow = Some(id.to_owned());
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// 读完整请求（头 + Content-Length 体；体可能跨多次到达）。
    fn read_complete_request(stream: &mut TcpStream) -> Option<String> {
        use std::io::Read as _;
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let text = String::from_utf8_lossy(&buffer).into_owned();
            if let Some(header_end) = text.find("\r\n\r\n") {
                let body_have = buffer.len() - header_end - 4;
                let want = text
                    .lines()
                    .find_map(|line| {
                        if line.to_ascii_lowercase().starts_with("content-length:") {
                            line.split_once(':')
                                .and_then(|(_, value)| value.trim().parse::<usize>().ok())
                        } else {
                            None
                        }
                    })
                    .unwrap_or(0);
                if body_have >= want {
                    return Some(text);
                }
            }
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => {
                    return if buffer.is_empty() {
                        None
                    } else {
                        Some(String::from_utf8_lossy(&buffer).into_owned())
                    };
                }
                Ok(read) => buffer.extend_from_slice(&chunk[..read]),
            }
            if buffer.len() > 65536 {
                return Some(String::from_utf8_lossy(&buffer).into_owned());
            }
        }
    }

    fn mux_item(stream_id: &str, value: Value) -> String {
        json!({"type": "item", "streamId": stream_id, "value": value}).to_string()
    }

    fn server_text_frame(payload: &[u8]) -> Vec<u8> {
        let mut frame = vec![0x81u8]; // FIN + text
        let len = payload.len();
        if len < 126 {
            frame.push(len as u8);
        } else {
            frame.push(126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        }
        frame.extend_from_slice(payload);
        frame
    }

    /// 假宿主完成握手后保持 TCP 打开，却不再送任何心跳或数据：
    /// 客户端必须识别半开连接，不能永久维持“已连接”。
    #[test]
    fn silent_mux_host_triggers_link_down() {
        use crate::dsh::backend::DshEvent;
        use std::sync::atomic::AtomicU64;
        use std::sync::mpsc;

        let host = MuxHost::spawn();
        let (events_tx, events_rx) = mpsc::sync_channel(16);
        let epoch = Arc::new(AtomicU64::new(1));
        let _controller = open(
            host.port,
            "dsh-auth-t=v1.s",
            Some("session-9"),
            events_tx,
            1,
            &epoch,
        )
        .expect("mux opens");
        let deadline = Instant::now() + Duration::from_secs(9);
        let mut link_down = None;
        while Instant::now() < deadline {
            match events_rx.recv_timeout(Duration::from_millis(250)) {
                Ok(DshEvent::LinkDown { reason, .. }) => {
                    link_down = Some(reason);
                    break;
                }
                Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        assert!(
            link_down
                .as_deref()
                .is_some_and(|reason| reason.contains("heartbeat"))
        );
    }

    /// S3 集成判别：握手带 cookie → 三流 open 上行 → 下行翻译进
    /// DshFrame → follow 切换（cancel+reopen）→ 审批应答经
    /// `$events/result`（args 包裹 + clientId 关联）。
    #[test]
    fn mux_connection_translates_streams_and_carries_answers() {
        use crate::dsh::backend::{self, DshEvent, DshTask};
        use crate::dsh::client::DshClient;
        use crate::dsh::frames::DshFrame;
        use std::sync::atomic::AtomicU64;
        use std::sync::mpsc;

        let host = MuxHost::spawn();
        let cookie = crate::dsh::client::exchange_token(host.port, "good").expect("token exchange");
        let (events_tx, events_rx) = mpsc::sync_channel(16);
        let epoch = Arc::new(AtomicU64::new(1));
        let controller =
            open(host.port, &cookie, Some("session-9"), events_tx, 1, &epoch).expect("mux opens");

        // 下行翻译：ready（无帧）→ Subscribed 锚 → 事件 → 审批。
        let mut seen = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        while seen.len() < 3 && Instant::now() < deadline {
            if let Ok(DshEvent::Frame { frame, .. }) = events_rx.try_recv() {
                seen.push(frame);
            } else {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        assert!(
            matches!(&seen[0], DshFrame::Subscribed { last_seq: 10, .. }),
            "{seen:?}"
        );
        assert!(matches!(&seen[1], DshFrame::SessionEvent { event, .. } if event.seq == 11));
        assert!(matches!(&seen[2], DshFrame::ApprovalRequested { rpc_id, .. } if rpc_id == "ev-1"));

        // 上行：三流 open 到达假宿主（下行帧先到不保证服务器读泵已
        // 记录上行——CI 时序下必须轮询等）。
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let upstream = host.upstream_texts();
            let events_open = upstream.iter().any(|t| {
                t.contains("\"streamId\":\"events\"") && t.contains("\"endpoint\":\"$events\"")
            });
            let follow_open = upstream
                .iter()
                .any(|t| t.contains("\"endpoint\":\"session/follow\""));
            if events_open && follow_open {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "stream opens not recorded: {upstream:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }

        // follow 切换：cancel + 重新 open。
        controller.follow("session-9"); // History 补拉不得重启同一订阅。
        controller.follow("session-2");
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let upstream = host.upstream_texts();
            let cancelled = upstream.iter().any(|t| t.contains("\"type\":\"cancel\""));
            let reopened = upstream
                .iter()
                .any(|t| t.contains("session-2") && t.contains("session/follow"));
            if cancelled && reopened {
                let opens: Vec<Value> = upstream
                    .iter()
                    .map(|text| serde_json::from_str::<Value>(text).unwrap())
                    .filter(|frame| frame["endpoint"] == "session/follow")
                    .collect();
                let ids: std::collections::HashSet<_> = opens
                    .iter()
                    .map(|frame| frame["streamId"].as_str().unwrap())
                    .collect();
                assert_eq!(
                    ids.len(),
                    opens.len(),
                    "cancel is asynchronous: never reuse a stream ID"
                );
                assert_eq!(
                    opens.len(),
                    2,
                    "same-session history must not restart follow"
                );
                break;
            }
            assert!(
                Instant::now() < deadline,
                "follow switch frames: {upstream:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }

        // 审批应答：worker 路径（Typert client + AdoptMux 语义的 mux）。
        let next = events_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("new follow snapshot");
        assert!(
            matches!(next, DshEvent::Frame { frame: DshFrame::Subscribed { session_id, last_seq:20 }, .. } if session_id == "session-2"),
            "must survive asynchronous cancel and ignore its late error"
        );
        let client = DshClient::new(host.port).with_cookie(&cookie);
        let mut port = host.port;
        let reply = backend::run_task(
            &DshTask::Respond {
                rpc_id: "ev-1".into(),
                result: json!({"outcome": "allowed-once"}),
            },
            &mut { client },
            &mut port,
            Some(&controller),
        );
        assert!(
            reply.is_none(),
            "a gateway receipt must not announce that an approval was settled: {reply:?}"
        );
        let results = host.results();
        assert_eq!(
            results.last(),
            Some(&json!({
                "clientId": "client-7",
                "eventId": "ev-1",
                "outcome": {"kind": "result", "value": "allowed-once"}
            })),
            "$events/result carries the args-wrapped answer"
        );
        let mut client = DshClient::new(host.port).with_cookie(&cookie);
        assert!(
            backend::run_task(
                &DshTask::DelegateInteraction {
                    rpc_id: "ev-background".into()
                },
                &mut client,
                &mut port,
                Some(&controller),
            )
            .is_none()
        );
        assert_eq!(
            host.results().last(),
            Some(&json!({
                "clientId": "client-7",
                "eventId": "ev-background",
                "outcome": {"kind": "next"}
            }))
        );

        // History：先切 follow 取得真实游标，但首屏只取尾页；上翻再用
        // beforeSeq 拉一页，worker 不得自行循环到起点。
        let reply = backend::run_task(
            &DshTask::History {
                session: "session-3".into(),
            },
            &mut { DshClient::new(host.port).with_cookie(&cookie) },
            &mut port,
            Some(&controller),
        );
        match reply {
            Some(crate::dsh::backend::TaskReply::History {
                events,
                first_seq,
                has_more,
                ..
            }) => {
                assert_eq!(
                    events.iter().map(|event| event.seq).collect::<Vec<_>>(),
                    vec![3],
                    "initial history materializes only the newest page"
                );
                assert_eq!(first_seq, Some(3));
                assert!(has_more);
            }
            other => panic!("History reply: {other:?}"),
        }
        let older = backend::run_task(
            &DshTask::OlderHistory(backend::OlderHistoryRequest {
                id: uuid::Uuid::new_v4(),
                session: "session-3".into(),
                generation: 1,
                before_seq: 3,
            }),
            &mut { DshClient::new(host.port).with_cookie(&cookie) },
            &mut port,
            Some(&controller),
        );
        match older {
            Some(crate::dsh::backend::TaskReply::OlderHistory {
                request,
                result:
                    Ok(backend::HistoryPage {
                        events,
                        first_seq,
                        has_more,
                    }),
            }) => {
                assert_eq!(request.before_seq, 3);
                assert_eq!(
                    events.iter().map(|event| event.seq).collect::<Vec<_>>(),
                    vec![0]
                );
                assert_eq!(first_seq, Some(0));
                assert!(!has_more);
                assert_eq!(events[0].data["content"][0]["text"], "earliest");
            }
            other => panic!("older History reply: {other:?}"),
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let upstream = host.upstream_texts();
            let paged = upstream
                .iter()
                .any(|t| t.starts_with("page:") && t.contains("session-3"));
            let followed = upstream
                .iter()
                .any(|t| t.contains("session-3") && t.contains("session/follow"));
            if paged && followed {
                let pages: Vec<Value> = upstream
                    .iter()
                    .filter_map(|text| text.strip_prefix("page:"))
                    .map(|text| serde_json::from_str::<Value>(text).unwrap())
                    .collect();
                assert_eq!(pages.len(), 2);
                assert!(
                    pages
                        .iter()
                        .all(|page| page["args"]["request"]["throughSeq"] == 20)
                );
                assert_eq!(pages[1]["args"]["request"]["beforeSeq"], 3);
                assert!(
                    pages
                        .iter()
                        .all(|page| { page["args"]["request"]["maxMessages"] == 50 })
                );
                break;
            }
            assert!(
                Instant::now() < deadline,
                "history page + follow switch: {upstream:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn history_pagination_rejects_nonprogress_instead_of_returning_partial_history() {
        let host = MuxHost::spawn();
        let (events_tx, _events_rx) = std::sync::mpsc::sync_channel(32);
        let epoch = Arc::new(AtomicU64::new(1));
        let controller = open(
            host.port,
            "dsh-auth-t=v1.s",
            Some("session-9"),
            events_tx,
            1,
            &epoch,
        )
        .unwrap();
        let mut client =
            crate::dsh::client::DshClient::new(host.port).with_cookie("dsh-auth-t=v1.s");
        let mut port = host.port;
        for (task, expected) in [
            (
                crate::dsh::backend::DshTask::History {
                    session: "empty-page".into(),
                },
                "without backwards progress",
            ),
            (
                crate::dsh::backend::DshTask::OlderHistory(
                    crate::dsh::backend::OlderHistoryRequest {
                        id: uuid::Uuid::new_v4(),
                        session: "repeated-page".into(),
                        generation: 1,
                        before_seq: 3,
                    },
                ),
                "outside the requested cut",
            ),
        ] {
            let reply =
                crate::dsh::backend::run_task(&task, &mut client, &mut port, Some(&controller));
            use crate::dsh::backend::{DshTask, TaskReply};
            let message = match (task, reply) {
                (DshTask::History { .. }, Some(TaskReply::Failed(message))) => message,
                (
                    DshTask::OlderHistory(request),
                    Some(TaskReply::OlderHistory {
                        request: reply,
                        result: Err(message),
                    }),
                ) => {
                    assert_eq!(request, reply);
                    message
                }
                (_, reply) => {
                    panic!("bad pagination must fail with the right ownership: {reply:?}")
                }
            };
            assert!(message.contains(expected), "{message}");
        }
    }

    /// 缺陷修复判别腿（2026-09-15，负责人 `clat dsh` 实机发现）：V3 宿主
    /// 的历史页携带规范信封（`startSeq`/`endSeq`）的替换事件（压缩摘要）。
    /// pre-fix 整页 Failed（一条解析失败 = 全页拒绝）→ TUI 只剩暂存的
    /// live 帧 → "打开会话只见最后一条消息"；post-fix 按形状改名后整页
    /// 正常装载。
    #[test]
    fn typert_history_page_canonicalizes_the_v3_replacement_envelope() {
        let host = MuxHost::spawn();
        let (events_tx, _events_rx) = std::sync::mpsc::sync_channel(32);
        let epoch = Arc::new(AtomicU64::new(1));
        let controller = open(
            host.port,
            "dsh-auth-t=v1.s",
            Some("session-9"),
            events_tx,
            1,
            &epoch,
        )
        .unwrap();
        let mut client =
            crate::dsh::client::DshClient::new(host.port).with_cookie("dsh-auth-t=v1.s");
        let mut port = host.port;
        let reply = crate::dsh::backend::run_task(
            &crate::dsh::backend::DshTask::History {
                session: "v3-shape-page".into(),
            },
            &mut client,
            &mut port,
            Some(&controller),
        );
        match reply {
            Some(crate::dsh::backend::TaskReply::History {
                events,
                first_seq,
                has_more,
                ..
            }) => {
                assert_eq!(events.len(), 2, "the whole page loads: {events:?}");
                assert_eq!(events[0].seq, 2);
                assert_eq!(first_seq, Some(2));
                assert!(!has_more);
                assert_eq!(
                    events[1].surface_op,
                    Some(crate::session::event::SurfaceOp::Replace { start: 2, end: 2 }),
                    "the v3 envelope arrives under the logical start/end names"
                );
                assert_eq!(events[1].source_event_seqs, Some(vec![2]));
            }
            other => panic!("v3-shaped page must load, not fail: {other:?}"),
        }
    }

    #[test]
    fn history_cursor_tracks_live_progress_resets_on_switch_and_unblocks_on_retirement() {
        let host = MuxHost::spawn();
        let (events_tx, events_rx) = std::sync::mpsc::sync_channel(32);
        let epoch = Arc::new(AtomicU64::new(1));
        let controller = open(
            host.port,
            "dsh-auth-t=v1.s",
            Some("session-9"),
            events_tx,
            1,
            &epoch,
        )
        .unwrap();
        // 三条初始下行是屏障：opening cursor=10，之后持久事件推进到11。
        for _ in 0..3 {
            events_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        assert_eq!(controller.history_cursor("session-9").unwrap(), 11);
        assert_eq!(
            controller.history_cursor("empty").unwrap(),
            -1,
            "empty target must not inherit the previous cursor"
        );
        assert_eq!(
            controller.history_cursor("session-9").unwrap(),
            20,
            "returning to a session waits for its new snapshot"
        );
        let (done_tx, done_rx) = channel();
        let waiter = controller.clone();
        std::thread::spawn(move || {
            let _ = done_tx.send(waiter.history_cursor("silent"));
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        while !host
            .upstream_texts()
            .iter()
            .any(|text| text.contains("silent"))
        {
            assert!(Instant::now() < deadline, "silent target was never opened");
            std::thread::sleep(Duration::from_millis(5));
        }
        epoch.store(2, Ordering::SeqCst);
        let error = done_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("retirement must wake the history waiter")
            .unwrap_err();
        assert!(error.contains("closed"), "{error}");
        assert!(
            controller
                .history_cursor("session-9")
                .unwrap_err()
                .contains("closed")
        );
    }

    /// F-C 判别：WS 升级必须带会话 cookie——无 cookie 的握手被
    /// 拒（401，非 101）。剥掉 mux::handshake 的 Cookie 头即红。
    #[test]
    fn mux_handshake_requires_the_session_cookie() {
        let host = MuxHost::spawn();
        let (events_tx, _events_rx) = std::sync::mpsc::sync_channel(4);
        let epoch = Arc::new(AtomicU64::new(1));
        let error = open(
            host.port,
            "dsh-auth-forged=v1.nope",
            Some("session-9"),
            events_tx,
            1,
            &epoch,
        )
        .expect_err("a forged cookie must not pass the upgrade gate");
        assert!(
            error.contains("401") || error.contains("refused"),
            "the refusal surfaces the carrier status: {error}"
        );
    }

    /// 握手超时判别（v1.3.0 CI 病历，2026-09-08）：Windows runner 满载下
    /// 服务端首包可晚于 400ms——握手期必须用宽超时（5s），不得沿用读
    /// 循环的 250ms 轮询超时（pre-fix：延迟 400ms 的应答即握手超时红）。
    #[test]
    fn mux_handshake_tolerates_a_slow_first_response() {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            // 读走请求头。
            let mut buffer = Vec::new();
            let mut byte = [0u8; 1];
            while stream.read(&mut byte).is_ok_and(|n| n == 1) {
                buffer.push(byte[0]);
                if buffer.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(400));
            let _ = stream.write_all(
                b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\
                   Connection: Upgrade\r\nSec-WebSocket-Accept: bogus\r\n\r\n",
            );
        });
        let (events_tx, _events_rx) = std::sync::mpsc::sync_channel(4);
        let epoch = Arc::new(AtomicU64::new(1));
        let error = open(port, "dsh-auth-t=v1.s", None, events_tx, 1, &epoch)
            .expect_err("bogus accept fails the verification");
        // 延迟 400ms 的应答必须走到"验证拒绝"而不是"读超时"——走到
        // 验证说明首包已被耐心读完。
        assert!(
            !error.contains("cannot read the mux handshake"),
            "a slow first response must not trip the handshake timeout: {error}"
        );
    }

    #[test]
    fn assistant_frames_preserve_native_attempt_identity_and_index() {
        let chunk = json!({"type": "item", "streamId": "follow", "value": {
            "type": "assistant-stream",
            "frame": {"type": "chunk", "attemptId": "a-1", "revision": 1,
                      "index": 2, "time": 9,
                      "chunk": {"type": "text-delta", "text": "par"}}
        }});
        let translated = frames(&chunk.to_string());
        assert!(matches!(&translated[..], [DshFrame::AssistantStream {
                frame: AssistantStream::Chunk { attempt_id, index: 2, chunk }, ..
            }] if attempt_id == "a-1" && chunk["text"] == json!("par")));

        let start = json!({"type": "item", "streamId": "follow", "value": {
            "type": "assistant-stream",
            "frame": {"type": "start", "attemptId": "a-1", "revision": 1,
                      "startedAfterSeq": 5, "turn": 1, "step": 1}
        }});
        assert!(
            matches!(&frames(&start.to_string())[..], [DshFrame::AssistantStream {
                frame: AssistantStream::Start { attempt_id }, ..
            }] if attempt_id == "a-1")
        );
    }

    /// control 队列映射；流级 error 上浮为 StreamError（代际重开语义）。
    #[test]
    fn control_queue_maps_and_stream_errors_surface() {
        let queue = json!({"type": "item", "streamId": "control",
            "value": {"type": "queue", "sessionId": "s-1", "items": []}});
        assert!(
            matches!(&frames(&queue.to_string())[0], DshFrame::Queue { session_id, .. } if session_id == "s-1")
        );

        let error = json!({"type": "error", "streamId": "follow",
            "error": {"code": "gateway/internal", "message": "boom", "details": {}}});
        assert!(matches!(&frames(&error.to_string())[0],
            DshFrame::StreamError { message, retryable: false }
            if message == "follow gateway/internal (protocol): boom"));
    }

    /// 三类错误的恢复责任：短暂服务故障重连；请求缺目标由用户处理；
    /// 协议/签名漂移 fail-fast。错误码保留在可见文本中。
    #[test]
    fn gateway_error_categories_keep_reconnect_and_fail_fast_distinct() {
        for (code, category, retryable) in [
            ("gateway/ambiguous-endpoint", "protocol", false),
            ("gateway/arguments-invalid", "protocol", false),
            ("gateway/binding-invalid", "protocol", false),
            ("gateway/context-failed", "protocol", false),
            ("gateway/context-not-found", "request", false),
            ("gateway/context-unavailable", "transient", true),
            ("gateway/definition-unavailable", "protocol", false),
            ("gateway/input-invalid", "protocol", false),
            ("gateway/interactions-forbidden", "protocol", false),
            ("gateway/lookup-not-found", "request", false),
            ("gateway/invocation-unavailable", "protocol", false),
            ("gateway/lookup-failed", "protocol", false),
            ("gateway/lookup-unavailable", "protocol", false),
            ("gateway/method-unavailable", "protocol", false),
            ("gateway/peer-disposed", "protocol", false),
            ("gateway/protocol", "protocol", false),
            ("gateway/provider-mismatch", "protocol", false),
            ("gateway/result-invalid", "protocol", false),
            ("gateway/service-unavailable", "transient", true),
            ("gateway/signature-invalid", "protocol", false),
            ("gateway/uplink-overflow", "protocol", false),
            ("gateway/cancelled", "request", false),
            ("session/not-found", "request", false),
            ("remote-access/denied", "protocol", false),
            ("gateway/new-unknown", "protocol", false),
        ] {
            let error = json!({"type":"error", "streamId":"follow",
                "error":{"code":code, "message":"fault", "details":{"endpoint":"session/follow"}}});
            assert!(matches!(&frames(&error.to_string())[..],
                [DshFrame::StreamError { message, retryable: actual }]
                if *actual == retryable && message.contains(code) && message.contains(category)));
        }
    }
}
