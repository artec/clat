//! D-1 集成测试：内建 fake DSH host（std TcpListener：/api 路由 + WS
//! 升级 + 脚本化帧）——设计档案 §10 验收 1/2/4/7/8 的 CI 可跑形态
//! （无需 Node）。真实 dsh 的门控 e2e 走 live-validation 模式，不入套件。

use crate::dsh::backend::{DshTask, TaskReply};
use crate::dsh::client::{DshClient, looks_like_dsh};
use crate::dsh::connect::{ConnectFailure, ensure_online};
use crate::dsh::files;
use crate::dsh::frames::{DshFrame, parse_frame};
use crate::dsh::transcript::DshTranscript;
use crate::dsh::ws::{self, WsMessage};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// ---- fake host ----

struct FakeHost {
    port: u16,
    /// 收到的 respond 请求体（rpcId 断言用）。
    responds: Arc<Mutex<Vec<Value>>>,
    /// 收到的 (path, body) POST 记录（载荷形状断言用，D-2）。
    posts: Arc<Mutex<Vec<(String, String)>>>,
    /// 升级后推送的 mux 帧脚本。
    mux_script: Vec<String>,
    /// describe 应答（默认 DSH 形状；异形腿注入别的 JSON）。
    describe_value: Value,
    /// session/list 应答注入（None = 默认两条目；B-5 判别腿用）。
    sessions: Option<Value>,
    /// 升级完成后是否主动断开（断线腿）。
    close_after_push: bool,
}

impl FakeHost {
    fn spawn() -> Self {
        Self::spawn_with(json!({
            "version": "0.1.1-rc.2",
            "cwd": "/Users/dev/project",
            "provider": "deepseek",
            "model": "test-model",
            "attachedSessions": 1,
            "home": "/Users/dev",
            "canOpenPath": true
        }))
    }

    fn spawn_with(describe_value: Value) -> Self {
        Self::spawn_full(describe_value, Vec::new(), false)
    }

    fn spawn_full(describe_value: Value, mux_script: Vec<String>, close_after_push: bool) -> Self {
        Self::spawn_all(describe_value, None, mux_script, close_after_push)
    }

    fn spawn_all(
        describe_value: Value,
        sessions: Option<Value>,
        mux_script: Vec<String>,
        close_after_push: bool,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral");
        let port = listener.local_addr().unwrap().port();
        let host = Self {
            port,
            responds: Arc::new(Mutex::new(Vec::new())),
            posts: Arc::new(Mutex::new(Vec::new())),
            mux_script,
            describe_value,
            sessions,
            close_after_push,
        };
        let describe = host.describe_value.clone();
        let sessions = host.sessions.clone();
        let responds = Arc::clone(&host.responds);
        let posts = Arc::clone(&host.posts);
        let script = host.mux_script.clone();
        let close_after = host.close_after_push;
        std::thread::spawn(move || {
            serve(
                listener,
                describe,
                sessions,
                responds,
                posts,
                script,
                close_after,
            )
        });
        host
    }

    fn client(&self) -> DshClient {
        DshClient::new(self.port)
    }
}

fn serve(
    listener: TcpListener,
    describe: Value,
    sessions: Option<Value>,
    responds: Arc<Mutex<Vec<Value>>>,
    posts: Arc<Mutex<Vec<(String, String)>>>,
    mux_script: Vec<String>,
    close_after_push: bool,
) {
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let describe = describe.clone();
        let sessions = sessions.clone();
        let responds = Arc::clone(&responds);
        let posts = Arc::clone(&posts);
        let script = mux_script.clone();
        let close_after = close_after_push;
        std::thread::spawn(move || {
            if let Err(error) = handle(
                &mut stream,
                &describe,
                &sessions,
                &responds,
                &posts,
                &script,
                close_after,
            ) {
                let _ = writeln!(std::io::stderr(), "fake host: {error}");
            }
        });
    }
}

fn handle(
    stream: &mut TcpStream,
    describe: &Value,
    sessions: &Option<Value>,
    responds: &Arc<Mutex<Vec<Value>>>,
    posts: &Arc<Mutex<Vec<(String, String)>>>,
    mux_script: &[String],
    close_after_push: bool,
) -> Result<(), String> {
    let (method, path, body, _full_text) = read_http_request(stream)?;
    if method == "POST" {
        posts
            .lock()
            .expect("posts")
            .push((path.clone(), body.clone()));
    }
    if method == "GET" && (path == "/api/events.mux" || path == "/api/events.host") {
        // FakeHost 的 HTTP 面只服务一元调用；WS 腿由各测试的内联
        // listener 承担（脚本推送 + 纪律断言需要定制）。
        let _ = (mux_script, close_after_push);
        write_response(stream, 426, "{}")?;
        return Ok(());
    }
    let rpc_id = serde_json::from_str::<Value>(&body)
        .ok()
        .and_then(|value| {
            value
                .get("rpcId")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "invalid-request".to_owned());
    let value = match (method.as_str(), path.as_str()) {
        ("POST", "/api/host.describe") => describe.clone(),
        ("POST", "/api/session/list") => sessions.clone().unwrap_or_else(|| {
            json!({"items": [
                {"sessionId": "session-recent", "updatedAt": 2, "running": false, "blank": false, "cwd": "/w/recent"},
                {"sessionId": "session-old", "updatedAt": 1, "running": false, "blank": false},
            ]})
        }),
        ("POST", "/api/session/prompt") | ("POST", "/api/session/cancel") => {
            json!({"accepted": true})
        }
        // D-2：create 收养式——回显请求携带的 sessionId（无则新造）。
        ("POST", "/api/session/create") => {
            let session = serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|value| {
                    value.pointer("/payload/args/request/sessionId").and_then(Value::as_str).map(str::to_owned)
                })
                .unwrap_or_else(|| "session-created-fresh".to_owned());
            json!({"sessionId": session})
        }
        ("POST", "/api/session.history") => {
            json!({"events": []})
        }
        ("POST", "/api/session/modelCatalog") => {
            json!({
                "groups": [{"id": "deepseek", "name": "DeepSeek", "models": [
                    {"id": "test-model", "name": "Test Model"}
                ]}],
                "failures": [],
                "current": {"provider": "deepseek", "model": "test-model"}
            })
        }
        ("POST", "/api/respond") => {
            responds
                .lock()
                .expect("responds")
                .push(serde_json::from_str(&body).unwrap_or(Value::Null));
            json!({"accepted": true})
        }
        _ => {
            write_response(stream, 404, "{\"error\":\"no such route\"}")?;
            return Ok(());
        }
    };
    let response = json!({
        "type": "server-response",
        "rpcId": rpc_id,
        "result": {"ok": true, "value": value},
    });
    write_response(stream, 200, &response.to_string())
}

/// 极简 HTTP 读取（serve/tests 同款手法）：头到 `\r\n\r\n` + body 按
/// content-length。**假宿主共用件**（connect.rs 等测试模块的内联
/// listener 同用）：必须按 Content-Length 读完整——CI 病历（S2 轮×2、
/// S4 轮×1）证明 ureq 的 POST 在 GitHub Actions 上常分两段到达（头
/// 先、体后），单次 read 漏体会让 rpcId 回退占位值，客户端回显校验
/// 失败。契约由 `fake_host_request_reader_survives_segmented_arrival`
/// 钉死。返回 `(method, path, body, 完整文本)`——完整文本供需要检视
/// 头行的假宿主用（DV-10 凭据门校验 cookie）。
pub(crate) fn read_http_request(
    stream: &mut TcpStream,
) -> Result<(String, String, String, String), String> {
    let mut buffer = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        match stream.read(&mut byte) {
            Ok(0) => return Err("client closed mid-request".to_owned()),
            Ok(_) => {
                buffer.push(byte[0]);
                if buffer.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            Err(error) => return Err(format!("read error: {error}")),
        }
    }
    let head = String::from_utf8_lossy(&buffer).into_owned();
    let request_line = head.lines().next().unwrap_or_default().to_owned();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_owned();
    let path = parts.next().unwrap_or_default().to_owned();
    let content_length: usize = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.trim()
                .eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse().ok())?
        })
        .unwrap_or(0);
    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        stream.read_exact(&mut body).map_err(|e| e.to_string())?;
    }
    let body = String::from_utf8_lossy(&body).into_owned();
    let full_text = format!("{head}{body}");
    Ok((method, path, body, full_text))
}

fn write_response(stream: &mut TcpStream, status: u16, body: &str) -> Result<(), String> {
    let reason = if status == 200 { "OK" } else { "Error" };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream
        .write_all(head.as_bytes())
        .and_then(|_| stream.write_all(body.as_bytes()))
        .map_err(|error| error.to_string())
}

/// 假宿主读取器的分段到达契约（CI 病历 2026-09-07，同型第三犯：
/// connect.rs 假宿主单次 read，CI 上就绪轮询 20s 超时）。CI 上 ureq
/// 的 POST 常分两段到达——头先（含小写 `content-length:`）、体后；
/// 单次 read 只拿到头，rpcId 取不到回退占位值，客户端回显校验失败。
/// 本腿把分段钉成确定输入：头一段、体再劈两段——读取器必须拼完整。
/// 判别：回退单次 read（或漏读 body）即红（body 断言拿不到全文）。
#[test]
fn fake_host_request_reader_survives_segmented_arrival() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral");
    let port = listener.local_addr().unwrap().port();
    let body = r#"{"type":"client-request","rpcId":"rpc-split-1","method":"session/canOpenWorkspacePath","payload":{"args":{}}}"#;
    let sender = std::thread::spawn(move || {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        stream
            .write_all(
                format!(
                    "POST /api/session/canOpenWorkspacePath HTTP/1.1\r\n\
                     host: 127.0.0.1:{port}\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\n\r\n",
                    body.len()
                )
                .as_bytes(),
            )
            .unwrap();
        stream.flush().unwrap();
        // 头体分段屏障：头独立成段先行抵达。
        std::thread::sleep(Duration::from_millis(50));
        stream.write_all(&body.as_bytes()[..40]).unwrap();
        stream.flush().unwrap();
        std::thread::sleep(Duration::from_millis(50));
        stream.write_all(&body.as_bytes()[40..]).unwrap();
        stream.flush().unwrap();
        std::thread::sleep(Duration::from_millis(50));
    });
    let (mut stream, _) = listener.accept().expect("accept");
    let (method, path, read_body, _full_text) =
        read_http_request(&mut stream).expect("complete request");
    assert_eq!(method, "POST");
    assert_eq!(path, "/api/session/canOpenWorkspacePath");
    assert_eq!(read_body, body, "the body must reassemble across segments");
    sender.join().expect("sender finished");
}

fn server_text_frame(payload: &[u8]) -> Vec<u8> {
    let mut frame = vec![0x81];
    if payload.len() < 126 {
        frame.push(payload.len() as u8);
    } else {
        frame.push(126);
        frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    }
    frame.extend_from_slice(payload);
    frame
}

fn envelope_frame(method: &str, payload: Value) -> String {
    serde_json::to_string(&json!({
        "type": "server-request",
        "rpcId": format!("rpc-{method}"),
        "method": method,
        "payload": payload,
    }))
    .unwrap()
}

// ---- 集成腿 ----

#[test]
fn client_round_trips_against_the_fake_host() {
    let host = FakeHost::spawn();
    let client = host.client();

    let describe = client.describe().expect("describe");
    assert!(looks_like_dsh(&describe));
    assert_eq!(describe["version"], "0.1.1-rc.2");

    let list = client
        .call("session/list", json!({"_request": {}}))
        .expect("list");
    assert_eq!(list["items"][0]["sessionId"], "session-recent");

    let accepted = client
        .respond("rpc-approval-1", json!({"outcome": "allowed-once"}))
        .expect("respond");
    assert!(accepted);
    let seen = host.responds.lock().expect("responds");
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0]["rpcId"], "rpc-approval-1");
    assert_eq!(seen[0]["result"]["outcome"], "allowed-once");
}

/// FIX-2/CA-02（2026-08-24 审计，pre-fix 红）：RPC body 有界——合法
/// 信封 + >8 MiB padding 也必须在解析前被拒（transport 错误带 cap），
/// 而不是 `read_to_string` 无界物化。pre-fix：成功解析返回 Ok → 红。
#[test]
fn client_rejects_an_oversized_response_body() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral");
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let (_, _, body, _full_text) = read_http_request(&mut stream).expect("read request");
        let rpc_id = serde_json::from_str::<Value>(&body)
            .expect("request json")
            .get("rpcId")
            .and_then(Value::as_str)
            .expect("rpcId")
            .to_owned();
        // 合法信封 + 9 MiB padding：内容可解析，体积超载。
        let padding = "x".repeat(9 * 1024 * 1024);
        let response = json!({
            "type": "server-response",
            "rpcId": rpc_id,
            "result": {"ok": true, "value": {"pad": padding}},
        });
        let _ = write_response(&mut stream, 200, &response.to_string());
    });
    let error = DshClient::new(port)
        .call("host.describe", json!({}))
        .expect_err("an oversized body must be rejected at the carrier");
    assert_eq!(error.code, "transport", "{error:?}");
    assert!(error.message.contains("exceeds"), "{error:?}");
    server.join().expect("server");
}

#[test]
fn connect_flow_probe_spawn_and_not_installed_legs() {
    // 探测腿：只应答 host.describe 的旧宿主不能再被当成已连接。
    let host = FakeHost::spawn();
    match ensure_online(host.port, "/nonexistent/dsh", None) {
        Err(ConnectFailure::Failed(message)) => {
            assert!(message.contains("old describe protocol"), "{message}")
        }
        other => panic!("expected an upgrade failure, got {other:?}"),
    }

    // 异形服务占端口（describe 非 DSH 形状）+ 无可执行 + 无 home →
    // NotInstalled。
    let alien = FakeHost::spawn_with(json!({"hello": "world"}));
    match ensure_online(alien.port, "/nonexistent/dsh", None) {
        Err(ConnectFailure::NotInstalled) => {}
        other => panic!("expected NotInstalled, got {other:?}"),
    }
    // 有 ~/.dsh 迹象（home 存在）→ 通用失败（含 spawn 报错文案）。
    let home = std::env::temp_dir();
    match ensure_online(alien.port, "/nonexistent/dsh", Some(&home)) {
        Err(ConnectFailure::Failed(message)) => {
            assert!(message.contains("cannot start"), "{message}")
        }
        other => panic!("expected Failed, got {other:?}"),
    }
}

#[test]
fn ws_downlink_feeds_the_transcript_end_to_end() {
    // fake host 升级 mux 后按脚本推帧。
    let script = vec![
        envelope_frame(
            "session/subscribed",
            json!({"sessionId": "s1", "lastSeq": -1}),
        ),
        envelope_frame(
            "session/event",
            json!({"sessionId": "s1", "event": {
                "type": "user/message", "seq": 0, "time": 1700000000000i64,
                "data": {"content": [{"type": "text", "text": "hello dsh"}]},
                "surfaceOp": "append"
            }}),
        ),
        envelope_frame(
            "session/event",
            json!({"sessionId": "s1", "event": {
                "type": "assistant/chunk", "seq": 1, "time": 1700000000100i64,
                "data": {"turn": 1, "step": 1, "chunk": {"type": "text-delta", "index": 0, "text": "stream"}}
            }}),
        ),
        envelope_frame(
            "session/event",
            json!({"sessionId": "s1", "event": {
                "type": "assistant/message", "seq": 2, "time": 1700000000200i64,
                "data": {"turn": 1, "step": 1, "message": {
                    "role": "assistant",
                    "content": [{"type": "text", "text": "streamed answer"}],
                    "source": {"provider": "deepseek", "model": "test-model"}
                }},
                "surfaceOp": "append"
            }}),
        ),
    ];
    let script_len = script.len();
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        // 读取升级请求（头到 \r\n\r\n）。
        let mut buffer = Vec::new();
        let mut byte = [0u8; 1];
        while stream.read(&mut byte).is_ok_and(|n| n == 1) {
            buffer.push(byte[0]);
            if buffer.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        let head = String::from_utf8_lossy(&buffer).into_owned();
        let key = head
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.trim()
                    .eq_ignore_ascii_case("sec-websocket-key")
                    .then(|| value.trim().to_owned())
            })
            .expect("the client sends Sec-WebSocket-Key");
        let accept = ws::expected_accept(&key);
        let response = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\
             Connection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        stream.write_all(response.as_bytes()).unwrap();
        for frame in &script {
            stream
                .write_all(&server_text_frame(frame.as_bytes()))
                .unwrap();
        }
        // INV-D3 纪律腿：等 300ms——客户端必须一个字节都不发。
        let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
        let mut incoming = [0u8; 8];
        let received = stream.read(&mut incoming).unwrap_or(0);
        assert_eq!(received, 0, "the client must never send on the downlink");
    });

    let stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    let (sender, receiver) = mpsc::sync_channel(crate::dsh::backend::DSH_QUEUE_CAPACITY);
    ws::connect_downlink(
        stream,
        "/api/events.mux",
        &format!("127.0.0.1:{port}"),
        sender,
    )
    .expect("handshake");

    let mut transcript = DshTranscript::new();
    let mut model = crate::tui::conversation::ConversationModel::new();
    let mut frames = 0;
    let deadline = Instant::now() + Duration::from_secs(5);
    while frames < script_len {
        let message = receiver
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("frames arrive");
        let WsMessage::Text(text) = message else {
            panic!("unexpected non-text message: {message:?}");
        };
        match parse_frame(&text) {
            DshFrame::Subscribed { last_seq, .. } => {
                transcript.baseline(last_seq);
                frames += 1;
            }
            DshFrame::SessionEvent { event, .. } => {
                assert!(transcript.gap_before(&event).is_none(), "INV-D5: no gaps");
                transcript.apply(&mut model, &event);
                frames += 1;
            }
            other => panic!("unexpected frame: {other:?}"),
        }
    }
    // 转录终态：用户项 + 落定消息，无重复预览（D-2 §1.2 去模型化：
    // 模型实例由调用方持有）。
    model.ensure_rendered(80);
    let total = model.total_lines(crate::tui::conversation::ToolCardVisibility::Collapsed);
    let joined = (0..total)
        .map(|row| {
            model.row_plain_text(
                row,
                80,
                crate::tui::conversation::ToolCardVisibility::Collapsed,
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(joined.contains("hello dsh"), "{joined}");
    assert!(joined.contains("streamed answer"), "{joined}");
    assert_eq!(joined.matches("stream").count(), 1, "{joined}");
}

/// 断线腿（INV-D2/D4 的数据面）：宿主推完即断 → 客户端读到 Closed。
#[test]
fn ws_downlink_reports_disconnect() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut buffer = Vec::new();
        let mut byte = [0u8; 1];
        while stream.read(&mut byte).is_ok_and(|n| n == 1) {
            buffer.push(byte[0]);
            if buffer.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        let head = String::from_utf8_lossy(&buffer).into_owned();
        let key = head
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.trim()
                    .eq_ignore_ascii_case("sec-websocket-key")
                    .then(|| value.trim().to_owned())
            })
            .expect("key");
        let accept = ws::expected_accept(&key);
        let response = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\
             Connection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        stream.write_all(response.as_bytes()).unwrap();
        // 推一帧后直接弃连接（模拟宿主死亡）。
        stream
            .write_all(&server_text_frame(
                envelope_frame(
                    "session/subscribed",
                    json!({"sessionId": "s1", "lastSeq": -1}),
                )
                .as_bytes(),
            ))
            .unwrap();
        drop(stream);
    });

    let stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    let (sender, receiver) = mpsc::sync_channel(crate::dsh::backend::DSH_QUEUE_CAPACITY);
    ws::connect_downlink(
        stream,
        "/api/events.mux",
        &format!("127.0.0.1:{port}"),
        sender,
    )
    .expect("handshake");
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut saw_text = false;
    let mut saw_close = false;
    while Instant::now() < deadline {
        let Ok(message) = receiver.recv_timeout(Duration::from_millis(200)) else {
            break;
        };
        match message {
            WsMessage::Text(_) => saw_text = true,
            WsMessage::Ping(_) => {}
            WsMessage::Closed(_) | WsMessage::Failed(_) => {
                saw_close = true;
                break;
            }
        }
    }
    assert!(saw_text, "the baseline frame arrived");
    assert!(saw_close, "the disconnect is reported honestly (INV-D4)");
}

/// 门控真实腿（设计验收 §10-5 的无费用形态）：拉起真 `dsh web`，走
/// 完整探测/spawn/就绪 + describe + session/list + WS 握手。不发送
/// prompt（避免模型费用）。默认跳过；`CLAT_DSH_LIVE=1` 武装。
#[test]
fn live_dsh_web_connects_and_streams() {
    if std::env::var("CLAT_DSH_LIVE").as_deref() != Ok("1") {
        eprintln!("skipping: set CLAT_DSH_LIVE=1 and have dsh on PATH");
        return;
    }
    // 独立端口避免与用户在跑的实例冲突。
    let probe = TcpListener::bind("127.0.0.1:0").expect("free port probe");
    let port = probe.local_addr().unwrap().port();
    drop(probe);
    let online = ensure_online(port, "dsh", files::dsh_home().as_deref())
        .expect("the real dsh web comes online");
    let client = DshClient::new(online.port);
    let describe = client.describe().expect("describe");
    assert!(looks_like_dsh(&describe));
    let list = client
        .call("session/list", json!({"_request": {}}))
        .expect("session/list");
    assert!(list.get("items").is_some(), "{list}");
    // WS 下行握手（真宿主）。
    let stream = TcpStream::connect(("127.0.0.1", online.port)).expect("connect");
    let (sender, receiver) = mpsc::sync_channel(crate::dsh::backend::DSH_QUEUE_CAPACITY);
    ws::connect_downlink(
        stream,
        "/api/events.mux",
        &format!("127.0.0.1:{}", online.port),
        sender,
    )
    .expect("the real handshake verifies");
    // 空闲宿主的 mux 无附着会话即无基线帧——握手成功 + 连接在观察窗内
    // 保持稳定即为通过（事件流全链路由 fake-host e2e 腿覆盖；真实事件
    // 流待首次 dogfood 验证，记于设计档案实现修正记录）。
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        match receiver.recv_timeout(Duration::from_millis(200)) {
            Ok(WsMessage::Ping(_)) => continue,
            Ok(WsMessage::Text(text)) => {
                assert!(text.contains("server-request"), "{text}");
                return;
            }
            Ok(WsMessage::Closed(reason)) => panic!("closed: {reason}"),
            Ok(WsMessage::Failed(error)) => panic!("failed: {error}"),
            Err(_) => continue,
        }
    }
}

/// Create 任务若显式带了 sessionId，线上仍原样送出，假宿主回显同 id
///（判别：删掉 session_id 透传即红）。TUI 的 /resume 不再发这个任务：
/// 0.2.2-rc.5 对已有回合的 id 会另铸空白会话。
#[test]
fn create_adoption_sends_session_id_and_target_cwd_over_the_wire() {
    let host = FakeHost::spawn();
    let mut client = host.client();
    let mut port = host.port;
    let reply = crate::dsh::backend::run_task(
        &DshTask::Create {
            session_id: Some("session-target".into()),
            cwd: Some("/w/target-workspace".into()),
        },
        &mut client,
        &mut port,
        None,
    )
    .expect("reply");
    match reply {
        TaskReply::Created(session) => {
            assert_eq!(session, "session-target", "adoption echoes the same id");
        }
        other => panic!("expected Created, got {other:?}"),
    }
    let posts = host.posts.lock().expect("posts");
    let (path, body) = posts
        .iter()
        .find(|(path, _)| path == "/api/session/create")
        .expect("the create call reached the host");
    assert_eq!(path, "/api/session/create");
    let payload = serde_json::from_str::<Value>(body)
        .expect("body json")
        .pointer("/payload/args/request")
        .cloned()
        .expect("envelope payload");
    assert_eq!(payload["sessionId"], json!("session-target"));
    assert_eq!(payload["cwd"], json!("/w/target-workspace"));
}

/// B-5（2026-08-24 负责人 dogfood）判别：Restore 取**列表头**（宿主
/// newest-first 序），不做 blank 跳过——web 切到新开的空会话后列表头
/// 即它，clat dsh 应跟随（原「跳过 blank 落到旧的非空会话」即病历）。
/// 顺带断言选中条目的 cwd 随行带回（B-4 显示源）。判别：恢复 blank
/// 跳过即红（选中落到 session-old）。
#[test]
fn restore_picks_the_list_head_even_when_blank() {
    let host = FakeHost::spawn_all(
        json!({
            "version": "0.1.1-rc.2", "cwd": "/Users/dev/project",
            "provider": "deepseek", "model": "test-model",
            "attachedSessions": 1, "home": "/Users/dev", "canOpenPath": true
        }),
        Some(json!({"items": [
            {"sessionId": "session-blank-new", "updatedAt": 9, "running": false, "blank": true, "cwd": "/w/other"},
            {"sessionId": "session-old", "updatedAt": 1, "running": false, "blank": false, "cwd": "/w/clat"},
        ]})),
        Vec::new(),
        false,
    );
    let mut client = host.client();
    let mut port = host.port;
    let reply = crate::dsh::backend::run_task(
        &DshTask::Restore { prefer: None },
        &mut client,
        &mut port,
        None,
    )
    .expect("reply");
    match reply {
        TaskReply::Restored { session, cwd } => {
            assert_eq!(
                session.as_deref(),
                Some("session-blank-new"),
                "the list head wins even when blank (web parity)"
            );
            assert_eq!(cwd.as_deref(), Some("/w/other"));
        }
        other => panic!("expected Restored, got {other:?}"),
    }
}

/// 拍板 A（2026-08-24 客户端自记）判别：Restore 优先恢复 `prefer`
/// 指定的会话（仍在列表即命中，与列表序无关）；prefer 陈旧/缺席回落
/// 列表头。判别：删掉 prefer 分支即红（命中腿落到列表头会话）。
#[test]
fn restore_prefers_the_remembered_session() {
    let host = FakeHost::spawn_all(
        json!({
            "version": "0.1.1-rc.2", "cwd": "/Users/dev/project",
            "provider": "deepseek", "model": "test-model",
            "attachedSessions": 1, "home": "/Users/dev", "canOpenPath": true
        }),
        Some(json!({"items": [
            {"sessionId": "session-clat-head", "updatedAt": 99, "running": false, "blank": false, "cwd": "/w/clat"},
            {"sessionId": "session-aite", "updatedAt": 5, "running": false, "blank": false, "cwd": "/w/aite"},
        ]})),
        Vec::new(),
        false,
    );
    let mut client = host.client();
    let mut port = host.port;
    // 命中腿：记忆指向列表尾部（更旧）的 AITE 会话——仍恢复它。
    let reply = crate::dsh::backend::run_task(
        &DshTask::Restore {
            prefer: Some("session-aite".into()),
        },
        &mut client,
        &mut port,
        None,
    )
    .expect("reply");
    match reply {
        TaskReply::Restored { session, cwd } => {
            assert_eq!(session.as_deref(), Some("session-aite"));
            assert_eq!(cwd.as_deref(), Some("/w/aite"));
        }
        other => panic!("expected Restored, got {other:?}"),
    }
    // 陈旧腿：记忆的会话已不在宿主列表 → 回落列表头。
    let reply = crate::dsh::backend::run_task(
        &DshTask::Restore {
            prefer: Some("session-deleted".into()),
        },
        &mut client,
        &mut port,
        None,
    )
    .expect("reply");
    match reply {
        TaskReply::Restored { session, .. } => {
            assert_eq!(
                session.as_deref(),
                Some("session-clat-head"),
                "a stale memory falls back to the list head"
            );
        }
        other => panic!("expected Restored, got {other:?}"),
    }
}
