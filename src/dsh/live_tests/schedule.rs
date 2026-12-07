use super::*;
use crate::dsh::schedule::{Action, Entry, Reply, Status, Target, timing};

pub(super) fn exercise(client: &DshClient, home: &std::path::Path) {
    let session = client
        .call(
            "session/create",
            json!({"request":{"cwd":home.to_string_lossy(),"agentPreset":"standard"}}),
        )
        .unwrap();
    let session = session["sessionId"].as_str().unwrap().to_owned();
    let row = create(client, &session);
    exercise_calendar(client, &session);
    let paused = update(
        client,
        &row,
        json!({"active": false, "title": "Renamed fixture"}),
    );
    assert_eq!(paused.title, "Renamed fixture");
    assert_eq!(paused.status, Status::Paused);

    let stale = Action::Update {
        id: row.id.clone(),
        revision: row.updated_at,
        patch: json!({"active": true}),
    };
    assert_eq!(stale.execute(client).unwrap_err().code, "schedule_conflict");
    let resumed = update(client, &paused, json!({"active": true}));
    assert_eq!(resumed.status, Status::Active);
    assert!(
        matches!(Action::List.execute(client).unwrap(), Reply::List(rows)
        if rows.iter().any(|row| row.id == resumed.id && row.status == Status::Active))
    );
    let delivered = deliver(client, &resumed, &session);
    assert_eq!(delivered.scheduled_at, resumed.scheduled_at);
    assert!(
        matches!(Action::Remove { id: delivered.id.clone(), revision: delivered.updated_at }.execute(client).unwrap(),
        Reply::Removed(id) if id == resumed.id)
    );
    assert!(
        matches!(Action::List.execute(client).unwrap(), Reply::List(rows)
        if rows.iter().all(|row| row.id != resumed.id))
    );
}

fn exercise_calendar(client: &DshClient, session: &str) {
    for (title, spec) in [
        ("Daily fixture", "daily 09:00:00 UTC"),
        ("Weekly fixture", "weekly 09:00:00 UTC 1,3"),
    ] {
        let row = save(
            client,
            title,
            timing(spec).unwrap_or_else(|| panic!("calendar spec {spec}")),
            session,
        );
        assert!(
            matches!(Action::List.execute(client).unwrap(), Reply::List(rows)
            if rows.iter().any(|item| item.id == row.id && item.status == Status::Active))
        );
        assert!(matches!(
            Action::Remove {
                id: row.id,
                revision: row.updated_at
            }
            .execute(client)
            .unwrap(),
            Reply::Removed(_)
        ));
    }
}

fn save(client: &DshClient, title: &str, timing: serde_json::Value, session: &str) -> Entry {
    let Reply::Saved(row) = Action::Create {
        title: title.into(),
        prompt: "Synthetic scheduled delivery.".into(),
        timing,
        target: Target::Session {
            session_id: session.into(),
        },
    }
    .execute(client)
    .expect("create native scheduled fixture") else {
        panic!("missing creation receipt");
    };
    row
}

fn create(client: &DshClient, session: &str) -> Entry {
    save(
        client,
        "Scheduled fixture",
        timing("every 3600").unwrap(),
        session,
    )
}

fn update(client: &DshClient, row: &Entry, patch: serde_json::Value) -> Entry {
    let update = Action::Update {
        id: row.id.clone(),
        revision: row.updated_at.clone(),
        patch,
    };
    let Reply::Saved(row) = update
        .execute(client)
        .expect("revision-checked schedule update")
    else {
        panic!("missing update receipt");
    };
    row
}

fn deliver(client: &DshClient, row: &Entry, session: &str) -> Entry {
    let run = Action::Run {
        id: row.id.clone(),
        revision: row.updated_at.clone(),
    };
    let Reply::Delivered(delivered) = run.execute(client).expect("native manual inbox delivery")
    else {
        panic!("missing delivery receipt");
    };
    let history = Action::History {
        id: row.id.clone(),
        before: None,
    };
    let Reply::History(history) = history
        .execute(client)
        .expect("durable native delivery history")
    else {
        panic!("missing delivery history");
    };
    assert_eq!(history.records.len(), 1);
    assert_eq!(history.records[0].target_session_id, session);
    delivered
}
