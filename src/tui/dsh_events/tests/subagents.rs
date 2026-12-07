use super::*;
use std::io::Write;
use std::net::TcpListener;
use std::time::Duration;

#[test]
fn dsh_palette_opens_subagent_history_and_stop_requires_confirmation() {
    let (mut app, _tasks) = dsh_app();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let (events_tx, events_rx) = backend::event_channel();
    let dsh = app.dsh.as_mut().unwrap();
    dsh.era = crate::dsh::client::DshEra::Typert;
    dsh.client = DshClient::new(server.local_addr().unwrap().port()).with_typert_era();
    dsh.events = events_tx;
    app.dsh_projection_baseline(
        "session-test",
        serde_json::from_value(json!({
            "asOfSeq": 2,
            "values": {"subagentCatalog": [
                {"id": "child-test", "mode": "continuable", "label": "Inspection"}
            ]}
        }))
        .unwrap(),
    );
    app.open_command_palette();
    app.p1
        .command_palette
        .as_mut()
        .unwrap()
        .paste_filter("subagents");
    press(&mut app, KeyCode::Enter);
    assert!(app.workbench_is_modal());

    press(&mut app, KeyCode::Enter);
    let address = answer(
        &server,
        "session/events",
        json!({"records": [{"event": {
            "type": "user/message", "seq": 1,
            "data": {"content": [{"type": "text", "text": "delegated task"}]}
        }}]}),
    );
    assert_eq!(
        address.pointer("/request/address").unwrap(),
        &json!({"kind": "subagent", "parentSessionId": "session-test",
            "childSessionId": "child-test", "mode": "continuable"})
    );
    event(
        &mut app,
        events_rx.recv_timeout(Duration::from_secs(3)).unwrap(),
    );
    assert!(app.viewer_active());
    press(&mut app, KeyCode::Esc);
    assert!(!app.viewer_active());

    press(&mut app, KeyCode::Char('d'));
    press(&mut app, KeyCode::Esc);
    assert!(
        app.workbench_is_modal(),
        "Esc cancels the stop confirmation"
    );
    press(&mut app, KeyCode::Char('d'));
    press(&mut app, KeyCode::Enter);
    assert_eq!(
        answer(
            &server,
            "subagents/interruptByUser",
            json!({"accepted": true})
        ),
        json!({"childSessionId": "child-test"})
    );
    event(
        &mut app,
        events_rx.recv_timeout(Duration::from_secs(3)).unwrap(),
    );
}

fn press(app: &mut App, code: KeyCode) {
    app.handle_ui_event(UiEvent::Terminal(Event::Key(code.into())));
}

fn answer(server: &TcpListener, method: &str, value: Value) -> Value {
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut stream = loop {
        match server.accept() {
            Ok((stream, _)) => break stream,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(
                    Instant::now() < deadline,
                    "missing Host request for {method}"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("listen for {method}: {error}"),
        }
    };
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let (verb, path, body, _) = crate::dsh::read_test_http_request(&mut stream).unwrap();
    assert_eq!(verb, "POST");
    assert_eq!(path, format!("/api/{method}"));
    let request: Value = serde_json::from_str(&body).unwrap();
    let response = json!({
        "type": "server-response", "rpcId": request["rpcId"],
        "result": {"ok": true, "value": value}
    })
    .to_string();
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
        response.len()
    )
    .unwrap();
    request["payload"]["args"].clone()
}
