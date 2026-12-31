use super::*;

fn todo_pair() -> (ToolCall, ToolResult) {
    let todos = json!([{"content":"preserve the submitted text", "status":"pending"}]);
    let call = ToolCall {
        id: "a".into(),
        name: "todo_write".into(),
        arguments: json!({"todos":todos}),
    };
    let result = ToolResult {
        call_id: call.id.clone(),
        tool_name: call.name.clone(),
        is_error: false,
        output: json!({"ok":true, "todos":todos, "clat_runtime_feedback":{"code":"review"}}),
        blocks: vec![],
        image_parts: vec![],
    };
    (call, result)
}

#[test]
fn replay_and_batched_results_use_their_own_call_and_keep_feedback() {
    let (call, result) = todo_pair();
    let mut other = call.clone();
    other.id = "b".into();
    other.arguments["todos"][0]["content"] = json!("different");
    let mut changed = result.clone();
    changed.call_id = other.id.clone();
    let mut replay = result.clone();
    replay.tool_name.clear();
    replay.output = Value::String(result.output.to_string());
    let mut batch = [
        ModelItem::ToolCall(call.clone()),
        ModelItem::ToolCall(other),
        ModelItem::ToolResult(changed.clone()),
        ModelItem::ToolResult(replay),
    ];
    let plugin = PluginId::new("builtin.todo");
    project_pairs(&mut batch, |_| Some(plugin));
    assert_eq!(batch[2], ModelItem::ToolResult(changed));
    let ModelItem::ToolResult(projected) = &batch[3] else {
        unreachable!()
    };
    let live = receipt(plugin, &call, &result).unwrap();
    assert_eq!(
        live["clat_runtime_feedback"],
        result.output["clat_runtime_feedback"]
    );
    assert_eq!(projected.output, live.to_string());
    assert!(live.to_string().len() < result.output.to_string().len());
}

#[test]
fn uncertain_pairing_or_non_builtin_success_keeps_the_original() {
    let (call, result) = todo_pair();
    let plugin = PluginId::new("builtin.todo");
    let c = ModelItem::ToolCall(call.clone());
    let r = ModelItem::ToolResult(result.clone());
    for items in [
        vec![r.clone()],
        vec![c.clone(), c.clone(), r.clone()],
        vec![c, ModelItem::user_text("new turn"), r],
    ] {
        let mut projected = items.clone();
        project_pairs(&mut projected, |_| Some(plugin));
        assert_eq!(projected, items);
    }
    assert!(receipt(PluginId::new("external"), &call, &result).is_none());
    let mut error = result.clone();
    error.is_error = true;
    assert!(receipt(plugin, &call, &error).is_none());
    let mut mismatched = result.clone();
    mismatched.tool_name = "other".into();
    assert!(receipt(plugin, &call, &mismatched).is_none());
    let mut normalized = result;
    normalized.output["todos"][0]["content"] = json!("preserve the submitted text ");
    assert!(receipt(plugin, &call, &normalized).is_none());
}

#[test]
fn task_preserves_merged_evidence_and_differing_progress() {
    let progress = json!({"summary":"draft", "steps":["read the specification"], "questions":[], "next":"review"});
    let args = json!({"task_id":"t", "progress":progress});
    let saved = json!({"id":"t", "revision":3, "phase":"active","progress":{
        "summary":"draft","steps":progress["steps"],"questions":[],"next":"review again",
        "artifacts":[{"path":"report"}],"jobs":[{"id":"job"}],"required_tools":["read_file"]
    }});
    let mut projected = saved.clone();
    task(&args, &mut projected).unwrap();
    assert_eq!(projected["progress_from_call"], json!(["steps"]));
    projected
        .as_object_mut()
        .unwrap()
        .remove("progress_from_call");
    projected["progress"]["steps"] = args["progress"]["steps"].clone();
    assert_eq!(projected, saved);
    projected["bounded_view"] = json!(true);
    assert!(task(&args, &mut projected).is_none());
}

#[test]
fn goal_keeps_blockers_and_distinct_verification_results() {
    let args = json!({"operation":"complete","summary":"the requested file is present"});
    let mut saved = json!({"ok":true,"goal":{"phase":"blocked","lastResult":args["summary"],
        "blockedReason":{"code":"awaiting-user-acceptance"}}});
    assert!(goal(&args, &mut saved).is_none());
    saved["goal"]["phase"] = json!("complete");
    saved["goal"]["lastResult"] = json!("verified independently");
    assert!(goal(&args, &mut saved).is_none());
}
