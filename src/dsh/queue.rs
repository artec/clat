use super::client::{DshApiError, DshClient};
use base64::Engine as _;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DraftPart {
    Image(PathBuf),
    File(PathBuf),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Placement {
    #[default]
    NextTurn,
    NextStep,
}

impl Placement {
    fn key(self) -> &'static str {
        match self {
            Self::NextTurn => "next-turn",
            Self::NextStep => "next-step",
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub(crate) struct Item {
    pub(crate) id: String,
    pub(crate) content: Vec<Value>,
    #[serde(skip)]
    pub(crate) placement: Placement,
    #[serde(flatten)]
    metadata: serde_json::Map<String, Value>,
}

impl Item {
    pub(crate) fn text(&self) -> Option<String> {
        let mut blocks = Vec::with_capacity(self.content.len());
        for block in &self.content {
            if block["type"] != "text" {
                return None;
            }
            blocks.push(block["text"].as_str()?);
        }
        Some(blocks.join("\n"))
    }
}

pub(crate) fn next_turn(value: Option<&Value>) -> Vec<Item> {
    items(value, Placement::NextTurn, |_| true)
}

pub(crate) fn pending_steering(value: Option<&Value>) -> Vec<Item> {
    items(value, Placement::NextStep, |entry| {
        entry["source"]["kind"] == "user"
    })
}

fn items(
    value: Option<&Value>,
    placement: Placement,
    include: impl Fn(&Value) -> bool,
) -> Vec<Item> {
    value
        .and_then(|inbox| inbox[placement.key()].as_array())
        .into_iter()
        .flatten()
        .filter(|entry| include(entry))
        .filter_map(|entry| {
            let mut item: Item = serde_json::from_value(entry.clone()).ok()?;
            item.placement = placement;
            Some(item)
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Delivery {
    Immediate,
    Queued,
    Steer,
}

#[derive(Clone, Debug)]
pub(crate) enum Operation {
    Enqueue {
        prompt_id: uuid::Uuid,
        retry: bool,
        text: String,
        draft: u64,
        attachments: Vec<DraftPart>,
        delivery: Delivery,
    },
    Promote {
        id: String,
    },
    Remove {
        id: String,
        recall: Option<String>,
    },
    Edit {
        id: String,
        text: String,
    },
}

impl Operation {
    pub(crate) fn execute(&self, client: &DshClient, session: &str) -> Result<(), DshApiError> {
        let reply = match self {
            Self::Enqueue {
                prompt_id,
                retry,
                text,
                attachments,
                delivery,
                ..
            } => {
                if *retry && accepted_prompt(client, session, &prompt_id.to_string()) {
                    return Ok(());
                }
                prompt(
                    client,
                    session,
                    *prompt_id,
                    text,
                    attachments,
                    *delivery == Delivery::Steer,
                )
            }
            Self::Promote { id } => update(client, session, id, json!({"kind": "steer"})),
            Self::Remove { id, .. } => update(client, session, id, json!({"kind": "remove"})),
            Self::Edit { id, text } => update(
                client,
                session,
                id,
                json!({"kind": "edit", "content": [{"type": "text", "text": text}]}),
            ),
        }?;
        if reply["accepted"] == true {
            Ok(())
        } else {
            Err(DshApiError {
                code: "protocol".into(),
                message: "DSH did not acknowledge the queue operation".into(),
            })
        }
    }
}

fn prompt(
    client: &DshClient,
    session: &str,
    prompt_id: uuid::Uuid,
    text: &str,
    attachments: &[DraftPart],
    steer: bool,
) -> Result<Value, DshApiError> {
    let mut content = Vec::with_capacity(attachments.len() + 1);
    if !text.trim().is_empty() {
        content.push(json!({"type": "text", "text": text}));
    }
    let mut remaining = crate::session::attachments::MAX_RAW_BATCH_BYTES;
    for part in attachments {
        content.push(match part {
            DraftPart::Image(path) => image_part(path, &mut remaining)?,
            DraftPart::File(path) => file_part(client, session, path)?,
        });
    }
    let request_id = prompt_id.to_string();
    let request = json!({
        "sessionId": session,
        "requestId": request_id,
        "mode": if steer { "steer" } else { "queue" },
        "content": content,
    });
    let result = client.call("session/prompt", json!({"request": request}));
    match result {
        Ok(reply) if reply["accepted"] == true => Ok(reply),
        Err(error)
            if !matches!(error.code.as_str(), "transport" | "protocol")
                && !error.code.starts_with("http-") =>
        {
            Err(error)
        }
        _ if accepted_prompt(client, session, &request_id) => Ok(json!({"accepted": true})),
        _ => Err(DshApiError {
            code: "prompt-status-unknown".into(),
            message: "the Host could not confirm the prompt receipt".into(),
        }),
    }
}

fn accepted_prompt(client: &DshClient, session: &str, request_id: &str) -> bool {
    if client
        .call("session/state", json!({"request": {"sessionId": session}}))
        .is_ok_and(|state| contains_prompt(&state["queue"], "/rpcId", request_id))
    {
        return true;
    }
    client
        .call(
            "session/events",
            json!({"request": {
                "address": {"kind": "session", "sessionId": session}, "maxMessages": 12
            }}),
        )
        .is_ok_and(|page| history_has_prompt(&page["records"], request_id))
}

fn history_has_prompt(records: &Value, request_id: &str) -> bool {
    records.as_array().into_iter().flatten().any(|record| {
        let event = &record["event"];
        match event["type"].as_str() {
            Some("user/message") => event["data"]["source"]["rpcId"].as_str() == Some(request_id),
            Some("agent/inbox/spliced") => {
                contains_prompt(&event["data"]["inserted"], "/source/rpcId", request_id)
            }
            _ => false,
        }
    })
}

fn contains_prompt(list: &Value, path: &str, request_id: &str) -> bool {
    list.as_array().is_some_and(|items| {
        items
            .iter()
            .any(|item| item.pointer(path).and_then(Value::as_str) == Some(request_id))
    })
}

fn image_part(path: &Path, remaining: &mut u64) -> Result<Value, DshApiError> {
    let error = |message: String| DshApiError {
        code: "attachment".into(),
        message,
    };
    let (media_type, bytes) = crate::draft::image_snapshot(path).map_err(error)?;
    *remaining = remaining
        .checked_sub(bytes.len() as u64)
        .ok_or_else(|| error("image batch exceeds the configured byte limit".into()))?;
    Ok(json!({
        "type": "image",
        "mediaType": media_type,
        "name": path.file_name().unwrap_or_default().to_string_lossy(),
        "data": base64::engine::general_purpose::STANDARD.encode(bytes),
    }))
}

pub(crate) fn file_part(
    client: &DshClient,
    session: &str,
    path: &Path,
) -> Result<Value, DshApiError> {
    let bytes = crate::draft::file_snapshot(path, crate::media::MAX_ATTACHMENT_BYTES).map_err(
        |message| DshApiError {
            code: "attachment".into(),
            message,
        },
    )?;
    let value = client.call(
        "fileUploads/upload",
        json!({
            "agentId": session,
            "request": {
                "data": base64::engine::general_purpose::STANDARD.encode(bytes),
                "name": path.file_name().unwrap_or_default().to_string_lossy(),
            }
        }),
    )?;
    let receipt = value["receiptId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| DshApiError {
            code: "protocol".into(),
            message: "fileUploads/upload reply lacks receiptId".into(),
        })?;
    Ok(json!({"type": "file", "receiptId": receipt}))
}

fn update(
    client: &DshClient,
    session: &str,
    id: &str,
    action: Value,
) -> Result<Value, DshApiError> {
    client.call(
        "session/updateQueue",
        json!({
            "request": {"sessionId": session, "itemId": id, "action": action}
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inbox_rows_keep_placement_attachments_and_revision() {
        let message = |revision| {
            json!({
                "id": "queued",
                "revision": revision,
                "source": {"kind": "user"},
                "content": [
                    {"type": "text", "text": "Read the attachment"},
                    {"type": "file", "name": "notes.txt", "receiptId": "receipt"}
                ]
            })
        };
        let original = json!({"next-turn": [message(1)]});
        let revised = json!({"next-turn": [message(2)]});
        let moved = json!({"next-step": [message(1)]});
        let original = &next_turn(Some(&original))[0];
        assert_eq!(original.placement, Placement::NextTurn);
        assert_eq!(original.content[1]["receiptId"], "receipt");
        assert!(
            original.text().is_none(),
            "a text edit may not discard attachments"
        );
        assert_ne!(original, &next_turn(Some(&revised))[0]);
        let moved = &pending_steering(Some(&moved))[0];
        assert_eq!(moved.placement, Placement::NextStep);
        assert_ne!(original, moved);
    }

    #[test]
    fn receipt_reconciliation_requires_the_exact_native_identity() {
        let queued = json!([{"id":"item", "rpcId":"queued"}]);
        let records = json!([{"event":{"type":"user/message", "data":{
            "source":{"kind":"user", "rpcId":"consumed"}
        }}}]);
        assert!(contains_prompt(&queued, "/rpcId", "queued"));
        assert!(!contains_prompt(&queued, "/rpcId", "item"));
        assert!(contains_prompt(
            &records,
            "/event/data/source/rpcId",
            "consumed"
        ));
        assert!(!contains_prompt(
            &records,
            "/event/data/source/rpcId",
            "queued"
        ));
    }

    #[test]
    fn image_attachment_part_preserves_bytes_and_rejects_corrupt_source() {
        let dir = std::env::temp_dir().join(format!("clat-dsh-image-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("a screenshot.png");
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(16, 16, image::Rgba([1, 2, 3, 255]))
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        std::fs::write(&path, bytes.get_ref()).unwrap();
        let mut remaining = bytes.get_ref().len() as u64;
        let native = image_part(&path, &mut remaining).unwrap();
        assert_eq!(remaining, 0);
        assert_eq!(native["type"], "image");
        assert_eq!(native["mediaType"], "image/png");
        assert_eq!(native["name"], "a screenshot.png");
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(native["data"].as_str().unwrap())
                .unwrap(),
            bytes.into_inner()
        );
        std::fs::write(&path, b"replacement").unwrap();
        let mut remaining = u64::MAX;
        assert_eq!(
            image_part(&path, &mut remaining).unwrap_err().code,
            "attachment"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
#[test]
fn read_after_lost_prompt_receipt_prevents_a_second_write() {
    use crate::dsh::tests::read_http_request;
    use std::io::Write as _;
    use std::net::TcpListener;
    use std::time::{Duration, Instant};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let prompt_id = uuid::Uuid::new_v4();
    let thread = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(8);
        for (index, expected) in ["prompt", "state", "events", "state", "events"]
            .into_iter()
            .enumerate()
        {
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "missing {expected} request");
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("accept: {error}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let (_, path, body, _) = read_http_request(&mut stream).unwrap();
            assert_eq!(path, format!("/api/session/{expected}"));
            let envelope: Value = serde_json::from_str(&body).unwrap();
            if index == 0 {
                assert_eq!(
                    envelope.pointer("/payload/args/request/requestId"),
                    Some(&json!(prompt_id.to_string()))
                );
                // Drop the socket after accepting the only write. The first read
                // still can't see it, but the explicit retry sees its exact id.
                continue;
            }
            let value = if index == 4 {
                json!({"records": [{"event": {
                    "type": "agent/inbox/spliced",
                    "data": {"inserted": [{"source": {"rpcId": prompt_id.to_string()}}]}
                }}]})
            } else {
                json!({"queue": [], "records": []})
            };
            let reply = json!({
                "type": "server-response",
                "rpcId": envelope["rpcId"],
                "result": {"ok": true, "value": value},
            })
            .to_string();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            )
            .unwrap();
        }
    });
    let client = DshClient::new(port).with_timeout(Duration::from_secs(2));
    let submit = |retry| Operation::Enqueue {
        prompt_id,
        retry,
        text: "unchanged draft".into(),
        draft: 0,
        attachments: Vec::new(),
        delivery: Delivery::Queued,
    };
    assert_eq!(
        submit(false).execute(&client, "fixture").unwrap_err().code,
        "prompt-status-unknown"
    );
    submit(true)
        .execute(&client, "fixture")
        .expect("the exact historical admission reconciles the lost reply");
    thread.join().unwrap();
}
