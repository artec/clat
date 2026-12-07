use super::*;
use crate::dsh::{
    backend::DshEvent,
    frames::DshFrame,
    mcp::{Action, Config, Edit, Endpoint, Frame, Reply, Server, Status},
};
use std::io::Write as _;
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::Receiver;

const NAME: &str = "clat-live-fixture";

pub(super) fn exercise(client: &DshClient, events: &Receiver<DshEvent>) {
    expect_roster(events, |rows| rows.iter().all(|row| row.name != NAME));
    let config = load(client);
    let stale = config.edit(NAME.to_owned(), Edit::Enabled(true)).unwrap();
    let endpoint = Endpoint::Stdio {
        command: "/usr/bin/env".into(),
        args: vec![
            "python3".into(),
            "-u".into(),
            "-c".into(),
            FIXTURE.to_owned(),
        ],
    };
    let config = edit(client, config, Edit::Add(endpoint));
    assert_eq!(config.enabled(NAME), Some(false));
    expect_state(events, Status::Disabled);
    assert_eq!(stale.execute(client).unwrap_err().code, "settings/conflict");
    let config = edit_fixture_endpoint(client, config);

    let Reply::Probed(report) = Action::Probe(NAME.to_owned())
        .execute(client)
        .expect("probe disabled server")
    else {
        panic!("expected probe outcome");
    };
    assert!(
        report.ok && report.close_confirmed && report.cleanup_error.is_none(),
        "MCP probe failed: {:?} {report:?}",
        report.message
    );
    assert_eq!(report.tool_names, ["echo_fixture"]);

    let config = edit(client, config, Edit::Enabled(true));
    let connected = Status::Connected { tool_count: 1 };
    assert_eq!(config.enabled(NAME), Some(true));
    expect_state(events, connected.clone());
    assert!(matches!(
        Action::Restart(NAME.to_owned())
            .execute(client)
            .expect("restart"),
        Reply::Restarted
    ));
    expect_state(events, connected);

    let config = edit(client, config, Edit::Enabled(false));
    expect_state(events, Status::Disabled);
    assert!(config.removable(NAME));
    let config = edit(client, config, Edit::Remove);
    assert!(!config.contains(NAME));
    expect_roster(events, |rows| rows.iter().all(|row| row.name != NAME));
}

fn edit_fixture_endpoint(client: &DshClient, config: Config) -> Config {
    let before = config.endpoint(NAME).expect("configured fixture endpoint");
    let Endpoint::Stdio { command, mut args } = before.clone() else {
        panic!("expected a stdio endpoint");
    };
    args.push("fixture-argument".into());
    let after = Endpoint::Stdio { command, args };
    let config = edit(
        client,
        config,
        Edit::Endpoint {
            before,
            after: after.clone(),
        },
    );
    assert!(config.endpoint(NAME).as_ref() == Some(&after));
    assert_eq!(config.enabled(NAME), Some(false));
    config
}

pub(super) fn exercise_http(
    client: &DshClient,
    events: &Receiver<DshEvent>,
    reconnect: impl FnOnce(),
) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("loopback MCP fixture");
    listener.set_nonblocking(true).unwrap();
    let fixture = Endpoint::Http {
        url: format!("http://{}/mcp", listener.local_addr().unwrap()),
    };
    let (close, lifetime) = std::sync::mpsc::channel::<()>();
    let server = std::thread::spawn(move || {
        while matches!(
            lifetime.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ) {
            match listener.accept() {
                Ok((stream, _)) => reply_http(stream),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("loopback MCP accept: {error}"),
            }
        }
    });
    let config = edit(client, load(client), Edit::Add(fixture.clone()));
    assert!(config.endpoint(NAME).as_ref() == Some(&fixture));
    expect_state(events, Status::Disabled);
    let Reply::Probed(report) = Action::Probe(NAME.to_owned())
        .execute(client)
        .expect("probe disabled HTTP server")
    else {
        panic!("expected HTTP probe outcome");
    };
    assert!(report.ok && report.close_confirmed, "{report:?}");
    assert_eq!(report.tool_names, ["http_fixture"]);
    assert_eq!(load(client).enabled(NAME), Some(false));

    let config = edit(client, config, Edit::Enabled(true));
    expect_http_connected(events);
    reconnect();
    let config = edit(client, config, Edit::Enabled(false));
    expect_state(events, Status::Disabled);
    assert!(!edit(client, config, Edit::Remove).contains(NAME));
    expect_roster(events, |rows| rows.iter().all(|row| row.name != NAME));
    drop(close);
    server.join().expect("loopback MCP fixture exits");
}

pub(super) fn expect_http_connected(events: &Receiver<DshEvent>) {
    expect_state(events, Status::Connected { tool_count: 1 });
}

fn reply_http(mut stream: TcpStream) {
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let Ok((request, body)) = super::model::read_request(&stream) else {
        return;
    };
    if !request.starts_with("POST /mcp ") {
        let _ = stream.write_all(b"HTTP/1.1 405 Method Not Allowed\r\nAllow: POST\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    }
    let request: serde_json::Value = serde_json::from_str(&body).expect("MCP JSON-RPC request");
    if request.get("id").is_none() {
        let _ = stream
            .write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    }
    let outcome = match request["method"].as_str() {
        Some("server/discover") => {
            json!({"error": {"code": -32601, "message": "Method not found"}})
        }
        Some("initialize") => json!({"result": {
            "protocolVersion": request["params"]["protocolVersion"],
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "http-fixture", "version": "1"},
        }}),
        Some("tools/list") => json!({"result": {
            "tools": [{"name": "http_fixture", "inputSchema": {"type": "object"}}],
        }}),
        method => panic!("unexpected MCP fixture method {method:?}"),
    };
    let mut response = outcome;
    response["jsonrpc"] = json!("2.0");
    response["id"] = request["id"].clone();
    let response = response.to_string();
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
        response.len()
    );
}

fn load(client: &DshClient) -> Config {
    let Reply::Loaded(Some(config)) = Action::Load.execute(client).expect("MCP settings") else {
        panic!("missing MCP manager namespace");
    };
    assert!(config.writable());
    config
}

fn edit(client: &DshClient, config: Config, edit: Edit) -> Config {
    let Reply::Edited(config) = config
        .edit(NAME.into(), edit)
        .unwrap()
        .execute(client)
        .expect("MCP settings edit")
    else {
        panic!("expected changed MCP configuration");
    };
    config
}

fn expect_state(events: &Receiver<DshEvent>, status: Status) {
    expect_roster(events, |rows| {
        rows.iter()
            .any(|row| row.name == NAME && row.configured && row.status == status)
    });
}

fn expect_roster(events: &Receiver<DshEvent>, satisfies: impl Fn(&[Server]) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let event = events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("the live MCP stream publishes the expected status");
        if let DshEvent::Frame {
            frame: DshFrame::Mcp(frame),
            ..
        } = event
        {
            match frame {
                Frame::Roster(rows) if satisfies(&rows) => return,
                Frame::Roster(_) => {}
                error => panic!("native MCP stream failed: {error:?}"),
            }
        }
    }
}

const FIXTURE: &str = r#"
import json
import sys

for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue
    method = request["method"]
    if method == "initialize":
        result = {
            "protocolVersion": request["params"]["protocolVersion"],
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "fixture", "version": "1"},
        }
    elif method == "tools/list":
        result = {"tools": [{
            "name": "echo_fixture",
            "description": "fixture tool",
            "inputSchema": {"type": "object"},
        }]}
    else:
        result = {}
    print(json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}), flush=True)
"#;
