//! One Goal round, two model routes. No quota or model service is contacted.
use super::*;

#[derive(Default)]
struct SwitchBeforeOutput(Mutex<Vec<(bool, bool)>>);

impl TestModelScript for SwitchBeforeOutput {
    fn stream(
        &self,
        r: crate::ModelRequest<'_>,
        _: &mut dyn crate::ModelEventSink,
    ) -> Result<crate::ModelResponse, crate::ModelError> {
        if r.tools.is_empty() {
            return Ok(response("Title", crate::FinishReason::Completed, 1, 1));
        }
        let backup = r
            .options
            .request_prefix
            .as_deref()
            .unwrap_or("")
            .contains(r#""id":"backup""#);
        let tail = r.options.request_tail.as_deref().unwrap_or("");
        let notice = tail.contains("operation=handoff");
        if notice {
            assert_eq!(tail.matches("operation=handoff").count(), 1);
            assert!(tail.contains(if backup {
                "10% remaining"
            } else {
                "18% remaining"
            }));
        }
        let mut trace = self.0.lock().unwrap();
        // One request can be retried by the transport before route selection.
        if !backup && let Some(first) = trace.first() {
            assert_eq!(*first, (false, notice));
        } else {
            trace.push((backup, notice));
        }
        if !backup {
            return Err(crate::ModelError::server("synthetic 503"));
        }
        if trace.len() == 2 {
            assert!(goal_round(r.items, 1));
            assert!(r.tools.iter().any(|t| t.name == "update_goal"));
            return Ok(goal_tool("progress", 1, "saved before second request"));
        }
        assert!(r.items.iter().any(|item| matches!(item,
            crate::ModelItem::ToolResult(result) if result.call_id == "progress-1" && !result.is_error
        )));
        Err(crate::ModelError::request("end of route probe"))
    }
}

fn armed_goal(
    threshold: u8,
    low_backup: bool,
    script: Arc<SwitchBeforeOutput>,
) -> (TrustedProjectApplication, std::path::PathBuf, u64) {
    let (storage, root) = roots("goal-failover-notice");
    std::fs::create_dir_all(&root).unwrap();
    let mut app = BootstrapApplication::open(Project::new(&root), storage.clone())
        .unwrap()
        .with_permission_modes()
        .authorize_and_mount_with_provider(Arc::new(TestProviderPlugin {
            behavior: TestBehavior::Scripted(script),
        }))
        .unwrap();
    configure_test_model(&app);
    app.monitor = Some(Arc::new(HandoffQuota {
        samples: AtomicUsize::new(0),
        second_samples: AtomicUsize::new(0),
        stop: Default::default(),
        trigger: HandoffTrigger::Warn,
        all_unavailable: low_backup,
    }));
    let (mut config, keys) = app.model_state().unwrap();
    config.model = "backup".into();
    app.save_model_profile("backup", &config, &keys).unwrap();
    let settings = crate::goal::HandoffSettings {
        profiles: vec!["profile:backup".into()],
        threshold,
        note: String::new(),
        use_for_goal: true,
        use_for_failover: true,
    };
    let queue = app.prepare_goal_handoff(&settings, None).unwrap();
    app.save_handoff_settings(Some(settings)).unwrap();
    let created = app
        .goal_service()
        .unwrap()
        .create_with_handoff("Review one result", queue)
        .unwrap();
    let armed = app.goal_arm(created.state.revision).unwrap();
    (app, storage, armed.state.revision)
}

fn trace_after_switch(threshold: u8, low_backup: bool) -> Vec<(bool, bool)> {
    let script = Arc::new(SwitchBeforeOutput::default());
    let (mut app, storage, _) = armed_goal(threshold, low_backup, script.clone());
    let (completion, rx) = mpsc::channel();
    let (handle, _) = app
        .start_goal_run(ApplicationRunRequest {
            message: crate::message::PendingMessage::text(""),
            approver: Arc::new(CountingApprover(Arc::new(AtomicUsize::new(0)))),
            asker: None,
            events: Box::new(Vec::<crate::RunEvent>::new()),
            completion,
        })
        .unwrap();
    handle.join().unwrap();
    let error = rx
        .recv_timeout(crate::test_support::HANG)
        .unwrap()
        .unwrap_err();
    assert!(error.error.contains("end of route probe"), "{error:?}");
    app.close().unwrap();
    crate::test_support::cleanup_tree(storage.parent().unwrap());
    script.0.lock().unwrap().clone()
}

#[test]
fn goal_failover_notice_tracks_the_serving_route() {
    // Primary 18% then 12%. Backups either 10% or 98%.
    let traces = [
        trace_after_switch(15, true),
        trace_after_switch(15, false),
        trace_after_switch(20, false),
        trace_after_switch(20, true),
    ];
    assert_eq!(
        traces,
        [
            vec![(false, false), (true, true), (true, false)],
            vec![(false, false), (true, false), (true, false)],
            vec![(false, true), (true, false), (true, false)],
            vec![(false, true), (true, true), (true, false)],
        ]
    );
}

#[test]
fn goal_route_switch_expires_only_unclaimed_notices() {
    let (app, storage, revision) = armed_goal(15, false, Arc::default());
    let goal = app.goal_service().unwrap();
    let low = crate::goal::LowAllowance {
        window_hours: Some(5),
        remaining: "10".into(),
        currency: None,
    };
    assert!(goal.notify_low_allowance(low.clone(), false));
    goal.begin_notice_route(false);
    assert!(!goal.notify_low_allowance(low.clone(), false));
    goal.begin_notice_route(true);
    assert!(goal.request_handoff(revision, "stale primary").is_err());

    assert!(goal.notify_low_allowance(low.clone(), true));
    goal.begin_notice_route(false);
    assert!(goal.request_handoff(revision, "stale backup").is_err());

    assert!(goal.notify_low_allowance(low.clone(), false));
    goal.request_handoff(revision, "accepted").unwrap();
    goal.begin_notice_route(true);
    assert_eq!(goal.take_handoff_request(), Some((low, "accepted".into())));
    app.close().unwrap();
    crate::test_support::cleanup_tree(storage.parent().unwrap());
}
