use super::*;

#[test]
fn saved_goals_do_not_direct_unrelated_or_planning_requests() {
    let (storage, root) = roots("goal-background");
    std::fs::create_dir_all(&root).unwrap();
    let probe = Arc::new(ContextProbe::default());
    let mut app = mount(
        &Project::new(&root),
        &storage,
        TestBehavior::Scripted(probe.clone()),
    );
    configure_test_model(&app);
    app.dispatch_command("/goal archived objective").unwrap();
    for stage in ["plan", "ordinary", "paused", "blocked", "complete"] {
        let revision = app.goal().unwrap().unwrap().state.revision;
        match stage {
            "plan" => app.set_plan_mode(true).unwrap(),
            "ordinary" => app.set_plan_mode(false).unwrap(),
            "paused" => {
                app.goal_pause(revision).unwrap();
            }
            "blocked" => {
                let active = app.goal_resume(revision).unwrap();
                app.goal_service()
                    .unwrap()
                    .block(active.state.revision, "waiting", "waiting for review")
                    .unwrap();
            }
            _ => {
                let active = app.goal_resume(revision).unwrap();
                app.goal_complete(active.state.revision, "done").unwrap();
            }
        }
        let before = app.goal().unwrap().unwrap();
        run_request(&mut app, "Explain this unrelated message only").unwrap();
        assert_eq!(app.goal().unwrap().unwrap(), before);
        let requests = probe.0.lock().unwrap();
        let system = requests.last().unwrap();
        assert!(system.contains("archived objective"));
        assert!(
            !system.contains("Use update_goal") && !system.contains("CLAT active goal"),
            "{stage}"
        );
    }
    app.close().unwrap();
    crate::test_support::cleanup_tree(storage.parent().unwrap());
}

#[test]
fn plan_filter_does_not_rewrite_user_owned_prompt_or_count_clock_as_todo() {
    let (storage, root) = roots("live-prompt-source");
    std::fs::create_dir_all(&root).unwrap();
    let mut app = mount(&Project::new(&root), &storage, TestBehavior::Panic);
    configure_test_model(&app);
    app.set_plan_mode(true).unwrap();
    let quote = format!(
        "Quoted guidance: {} (example)",
        crate::plugins::TODO_WORKFLOW_GUIDANCE
    );
    let request = serde_json::from_value(serde_json::json!({
        "scope":"user","expectedRevision":app.prompt_settings().unwrap().revision,
        "action":{"type":"upsert_custom","title":"quote","text":quote,"enabled":true}
    }))
    .unwrap();
    let settings = serde_json::to_value(app.save_prompts(request).unwrap()).unwrap();
    let row = settings["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == "live_todo")
        .unwrap();
    assert_eq!(row["bytes"], 0);
    assert_eq!(row["effective_enabled"], false);
    let (context, _) = app
        .inspect_context(&app.model_state().unwrap().0, app.freeze_prompts().unwrap())
        .unwrap();
    assert!(context.instructions.base.contains(&quote));
    assert_eq!(
        context
            .instructions
            .base
            .matches(crate::plugins::TODO_WORKFLOW_GUIDANCE)
            .count(),
        1
    );
    app.close().unwrap();
    crate::test_support::cleanup_tree(storage.parent().unwrap());
}
