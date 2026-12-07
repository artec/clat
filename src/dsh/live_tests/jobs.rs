use super::*;
use crate::dsh::{
    backend::DshEvent,
    frames::DshFrame,
    jobs::{self, Frame, Item, KillOutcome, Status, Stream},
};
use std::sync::mpsc::Receiver;

pub(super) fn exercise(client: &DshClient, port: u16, cookie: &str, home: &std::path::Path) {
    let owner = new_session(client, home);
    let other = new_session(client, home);
    let outcome = crate::dsh::commands::submit(client, &owner, "/permission danger-full-access")
        .expect("fixture session permission");
    assert!(
        matches!(outcome, crate::dsh::commands::Submission::Executed(execution)
        if matches!(execution.result, crate::dsh::commands::CommandOutcome::Success { .. }))
    );
    let (tx, rx) = std::sync::mpsc::sync_channel(64);
    let epoch = Arc::new(AtomicU64::new(1));
    let mux = mux::open(port, cookie, None, tx, 1, &epoch).expect("mux without transcript");
    let roster = mux.open_job(Stream::Rows { session: &owner }).unwrap();
    let secondary = mux.open_job(Stream::Rows { session: &other }).unwrap();
    assert!(matches!(next(&rx, &roster.id), Item::Rows { jobs } if jobs.is_empty()));
    assert!(matches!(next(&rx, &secondary.id), Item::Rows { jobs } if jobs.is_empty()));

    crate::dsh::queue::Operation::Enqueue {
        prompt_id: uuid::Uuid::new_v4(),
        retry: false,
        text: "clat background job fixture".into(),
        draft: 0,
        attachments: Vec::new(),
        delivery: crate::dsh::queue::Delivery::Immediate,
    }
    .execute(client, &owner)
    .expect("native prompt is accepted");
    let job = loop_until_job(&rx, &roster.id);
    assert_eq!(job.owner.as_deref(), Some(owner.as_str()));
    let secondary_after_start = mux.open_job(Stream::Rows { session: &other }).unwrap();
    assert!(
        matches!(next(&rx, &secondary_after_start.id), Item::Rows { jobs }
        if jobs.iter().all(|row| row.id != job.id))
    );
    assert_eq!(
        jobs::kill(client, &other, &job.id).unwrap_err().code,
        "job/not-found"
    );
    let output = mux
        .open_job(Stream::Output {
            owner: job.owner.as_deref(),
            job: &job.id,
        })
        .unwrap();
    assert_fixture_output(&rx, &output.id);
    assert_eq!(
        jobs::kill(client, &owner, &job.id).unwrap(),
        KillOutcome::Requested
    );
    loop {
        match next(&rx, &output.id) {
            Item::Output { .. } => {}
            Item::Status { job } => {
                assert_eq!(job.status, Status::Killed);
                break;
            }
            other => panic!("unexpected output stream item {other:?}"),
        }
    }
    assert_eq!(
        jobs::kill(client, &owner, &job.id).unwrap(),
        KillOutcome::AlreadyFinished
    );
    epoch.store(2, std::sync::atomic::Ordering::Relaxed);
}

fn assert_fixture_output(events: &Receiver<DshEvent>, id: &str) {
    let Item::Opened { from, .. } = next(events, id) else {
        panic!("expected output anchor")
    };
    assert_eq!(from, 0);
    let Item::Output {
        chunks,
        next: resume,
        lossy,
    } = next(events, id)
    else {
        panic!("expected fixture output")
    };
    let mut buffer = jobs::Output::default();
    buffer.anchor(from);
    assert!(buffer.update(chunks, resume, lossy));
    assert!(buffer.text.contains("synthetic job output"));
}

fn new_session(client: &DshClient, home: &std::path::Path) -> String {
    client
        .call(
            "session/create",
            json!({"request": {"cwd": home.to_string_lossy(), "agentPreset": "standard"}}),
        )
        .unwrap()["sessionId"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn loop_until_job(events: &Receiver<DshEvent>, id: &str) -> jobs::Job {
    loop {
        if let Item::Rows { jobs } = next(events, id)
            && let Some(job) = jobs
                .into_iter()
                .find(|job| job.label.contains("synthetic job output"))
        {
            assert_eq!(job.status, Status::Running);
            return job;
        }
    }
}

fn next(events: &Receiver<DshEvent>, id: &str) -> Item {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        if let DshEvent::Frame {
            frame: DshFrame::Job { stream, frame },
            ..
        } = events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("expected a native background job frame")
            && stream == id
        {
            return match frame {
                Frame::Item(item) => item,
                error => panic!("native job stream failed: {error:?}"),
            };
        }
    }
}
