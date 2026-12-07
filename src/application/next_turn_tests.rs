use super::*;

struct QueueGate(mpsc::Sender<()>, Mutex<mpsc::Receiver<()>>);
impl crate::permission::PermissionApprover for QueueGate {
    fn decide(
        &self,
        _: crate::PermissionRequest,
        cancel: &crate::model::CancelToken,
    ) -> crate::PermissionDecision {
        self.0.send(()).unwrap();
        while !cancel.is_cancelled() {
            if self
                .1
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_millis(10))
                .is_ok()
            {
                return crate::PermissionDecision::Allow;
            }
        }
        crate::PermissionDecision::Deny {
            reason: "cancelled".into(),
        }
    }
}

fn queued_fixture(
    label: &str,
) -> (
    TrustedProjectApplication,
    std::path::PathBuf,
    RunHandle,
    mpsc::Receiver<crate::ApplicationRunResult>,
    mpsc::Sender<()>,
) {
    let (storage, root) = roots(label);
    std::fs::create_dir_all(&root).unwrap();
    let mut app = mount(&Project::new(root), &storage, TestBehavior::RunCommand);
    configure_test_model(&app);
    let (entered, wait) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let (completion, result) = mpsc::channel();
    let handle = app
        .start_run(ApplicationRunRequest {
            message: crate::message::PendingMessage::text("current task"),
            asker: None,
            approver: Arc::new(QueueGate(entered, Mutex::new(gate))),
            events: Box::new(SharedEvents(Arc::new(Mutex::new(Vec::new())))),
            completion,
        })
        .unwrap();
    wait.recv_timeout(crate::test_support::HANG).unwrap();
    enqueue(&app, "queued-1", "next task").unwrap();
    (app, storage, handle, result, release)
}

fn enqueue(app: &TrustedProjectApplication, id: &str, text: &str) -> Result<(), ApplicationError> {
    app.enqueue_terminal_input(
        crate::message::PendingMessage::from_front_end(text, Some(id.into()), vec![]),
        crate::input::InputPlacement::NextTurn,
    )
}

fn queued_request() -> (
    ApplicationRunRequest,
    mpsc::Receiver<crate::ApplicationRunResult>,
) {
    let (completion, result) = mpsc::channel();
    (
        ApplicationRunRequest {
            message: crate::message::PendingMessage::text("ignored placeholder"),
            asker: None,
            approver: allow_all_approver(),
            events: Box::new(SharedEvents(Arc::new(Mutex::new(Vec::new())))),
            completion,
        },
        result,
    )
}

#[test]
fn unified_next_turn_admits_once_as_an_ordinary_turn() {
    let (mut app, storage, handle, result, release) = queued_fixture("pending-next-turn");
    enqueue(&app, "queued-1", "next task").unwrap();
    assert!(enqueue(&app, "queued-1", "different").is_err());
    assert_eq!(app.pending_inputs().items.len(), 1);
    assert_eq!(
        app.pending_inputs().items[0].placement,
        crate::input::InputPlacement::NextTurn
    );
    assert!(app.committed_admission("queued-1").is_none());
    release.send(()).unwrap();
    handle.join().unwrap();
    result
        .recv_timeout(crate::test_support::HANG)
        .unwrap()
        .unwrap();

    let (request, done) = queued_request();
    app.start_pending_input(request)
        .unwrap()
        .unwrap()
        .join()
        .unwrap();
    done.recv_timeout(crate::test_support::HANG)
        .unwrap()
        .unwrap();
    assert!(app.pending_inputs().items.is_empty());
    assert!(app.committed_admission("queued-1").is_some());
    assert_eq!(
        load_events(&storage)
            .iter()
            .filter(|e| e.event_type == "turn/start")
            .count(),
        2
    );
    app.close().unwrap();
    crate::test_support::cleanup_tree(storage.parent().unwrap());
}

#[test]
fn unified_next_turn_pause_and_recall_preserve_the_selected_input() {
    let (mut app, storage, handle, result, _) = queued_fixture("pending-next-turn-pause");
    enqueue(&app, "other", "keep queued").unwrap();
    app.promote_terminal_input("queued-1", 1).unwrap();
    assert_eq!(
        app.pending_inputs().items[0].placement,
        crate::input::InputPlacement::NextStep
    );
    handle.cancel();
    handle.join().unwrap();
    result
        .recv_timeout(crate::test_support::HANG)
        .unwrap()
        .unwrap();
    assert!(app.pending_inputs().paused);
    assert!(app.new_session().is_err());
    assert_eq!(
        app.pending_inputs().items[0].placement,
        crate::input::InputPlacement::NextTurn
    );
    let (request, _) = queued_request();
    assert!(app.start_pending_input(request).unwrap().is_none());
    assert!(
        app.recall_terminal_input("queued-1", 2, |_| Ok(()))
            .is_err()
    );
    assert_eq!(
        app.recall_terminal_input("queued-1", 1, |_| Ok(()))
            .unwrap()
            .text,
        "next task"
    );
    assert_eq!(app.pending_inputs().items[0].id, "other");
    app.delete_pending_input("other", 1).unwrap();
    app.new_session().unwrap();
    app.close().unwrap();
    crate::test_support::cleanup_tree(storage.parent().unwrap());
}
