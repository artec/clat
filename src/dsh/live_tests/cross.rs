use super::*;
use crate::dsh::commands::{Catalog, CommandOutcome, Submission, submit};
use crate::dsh::queue::{Delivery, Operation};
use std::io::Write as _;
use std::net::TcpStream;

pub(super) fn exercise(primary: &DshClient, port: u16, cookie: &str, session: &str) {
    let other = DshClient::new(port).with_cookie(cookie);
    same_command_catalog(primary, &other, session);
    permission_receipt_is_visible(&other, primary, session);
    missing_bundle_update_is_refused(primary);
}

pub(super) fn exercise_while_busy(
    primary: &DshClient,
    other: &DshClient,
    port: u16,
    cookie: &str,
    session: &str,
) {
    queue_edit_is_visible(primary, other, session);
    dropped_prompt_is_accepted_once(primary, other, port, cookie, session);
}

fn same_command_catalog(left: &DshClient, right: &DshClient, session: &str) {
    let names = |client: &DshClient| {
        let catalog = Catalog::read(client, session).expect("native command catalog");
        catalog
            .commands
            .iter()
            .map(|command| command.name.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(left), names(right));
}

fn permission_receipt_is_visible(writer: &DshClient, reader: &DshClient, session: &str) {
    assert!(matches!(
        submit(writer, session, "/permission workspace-write").expect("native permission"),
        Submission::Executed(execution) if matches!(execution.result, CommandOutcome::Success { .. })
    ));
    let seen = reader
        .call(
            "session/projections",
            json!({"request": {"sessionId": session}}),
        )
        .expect("permission projection");
    assert_eq!(
        seen["values"]["permissions"]["currentValue"],
        json!("workspace-write")
    );
}

fn queue_edit_is_visible(writer: &DshClient, editor: &DshClient, session: &str) {
    let prompt_id = uuid::Uuid::new_v4();
    Operation::Enqueue {
        prompt_id,
        retry: false,
        text: "shared queue item".into(),
        draft: 0,
        attachments: Vec::new(),
        delivery: Delivery::Queued,
    }
    .execute(writer, session)
    .expect("queue from the first connection");
    let id = queued_id(editor, session, &prompt_id.to_string());
    Operation::Edit {
        id: id.clone(),
        text: "edited from the other connection".into(),
    }
    .execute(editor, session)
    .expect("edit from the second connection");
    assert_eq!(
        queued_text(writer, session, &id),
        "edited from the other connection"
    );
    Operation::Remove {
        id: id.clone(),
        recall: None,
    }
    .execute(writer, session)
    .expect("remove from the first connection");
    assert!(
        queue_rows(editor, session)
            .iter()
            .all(|row| row["id"] != id)
    );
}

fn dropped_prompt_is_accepted_once(
    primary: &DshClient,
    other: &DshClient,
    port: u16,
    cookie: &str,
    session: &str,
) {
    let prompt_id = uuid::Uuid::new_v4();
    drop_prompt(port, cookie, session, &prompt_id);
    Operation::Enqueue {
        prompt_id,
        retry: true,
        text: "sent across a dropped receipt".into(),
        draft: 0,
        attachments: Vec::new(),
        delivery: Delivery::Queued,
    }
    .execute(primary, session)
    .expect("retry after the dropped receipt");
    let request = prompt_id.to_string();
    let matches = queue_rows(other, session)
        .into_iter()
        .filter(|row| row_request(row) == Some(request.as_str()))
        .count();
    assert_eq!(matches, 1);
    let id = queued_id(primary, session, &prompt_id.to_string());
    Operation::Remove { id, recall: None }
        .execute(other, session)
        .unwrap();
}

fn missing_bundle_update_is_refused(client: &DshClient) {
    let receipt = client
        .call(
            "pluginManager/updateBundle",
            json!({
                "name": "clat-absent-bundle",
                "version": "1.0.1",
                "options": {
                    "registry": "http://127.0.0.1:9",
                    "requestId": uuid::Uuid::new_v4().to_string()
                }
            }),
        )
        .expect("native update refusal");
    assert_eq!(receipt["result"]["changed"], false);
    assert_eq!(receipt["result"]["error"]["code"], "invalid-spec");
    assert_eq!(receipt["step"], "check");
}

fn drop_prompt(port: u16, cookie: &str, session: &str, prompt_id: &uuid::Uuid) {
    let body = json!({
        "type": "client-request",
        "rpcId": uuid::Uuid::new_v4().to_string(),
        "method": "session/prompt",
        "payload": {"args": {"request": {
            "sessionId": session,
            "requestId": prompt_id.to_string(),
            "mode": "queue",
            "content": [{"type": "text", "text": "sent across a dropped receipt"}]
        }}}
    });
    let payload = body.to_string();
    let mut socket = TcpStream::connect(("127.0.0.1", port)).expect("prompt socket");
    let request = format!(
        "POST /api/session/prompt HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\
         Content-Type: application/json\r\nCookie: {cookie}\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    socket.write_all(request.as_bytes()).expect("write prompt");
    let _ = socket.shutdown(std::net::Shutdown::Both);
}

fn queued_id(client: &DshClient, session: &str, request_id: &str) -> String {
    let rows = queue_rows(client, session);
    rows.iter()
        .find(|row| row_request(row) == Some(request_id))
        .and_then(|row| row["id"].as_str().map(str::to_owned))
        .unwrap_or_else(|| panic!("queued item {request_id} missing from {rows:?}"))
}

fn row_request(row: &serde_json::Value) -> Option<&str> {
    row["rpcId"]
        .as_str()
        .or_else(|| row["source"]["rpcId"].as_str())
        .or_else(|| row["id"].as_str())
}

fn queued_text(client: &DshClient, session: &str, id: &str) -> String {
    queue_rows(client, session)
        .into_iter()
        .find(|row| row["id"] == id)
        .and_then(|row| row["content"][0]["text"].as_str().map(str::to_owned))
        .expect("queued text")
}

fn queue_rows(client: &DshClient, session: &str) -> Vec<serde_json::Value> {
    let state = client
        .call("session/state", json!({"request": {"sessionId": session}}))
        .expect("queue state");
    state["queue"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("queue is not a list: {}", state["queue"]))
}
