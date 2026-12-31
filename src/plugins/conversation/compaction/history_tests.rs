use super::*;
use crate::model::{ModelError, ModelEventSink, ModelResponse};
use serde_json::json;

fn source(seq: u64, item: ModelItem) -> CompactionNode {
    CompactionNode {
        seq,
        checkpoint: false,
        item,
    }
}

fn failed() -> ModelItem {
    ModelItem::ToolResult(crate::tool::ToolResult {
        call_id: "operation-97".into(),
        tool_name: "test_tool".into(),
        is_error: true,
        output: json!({"code":"PERMISSION_DENIED","stderr":"x".repeat(160000)}),
        blocks: vec![],
        image_parts: vec![],
    })
}

#[test]
fn failures_survive_an_incomplete_summary_without_copying_raw_diagnostics() {
    let cp = evidence::frame(
        "summary",
        &[source(2, failed())],
        Some("session-A"),
        &|_| None,
    )
    .unwrap();
    assert!(cp.contains("operation-97") && cp.contains("PERMISSION_DENIED"));
    assert!(cp.contains("is_error") && !cp.contains("stderr"));
    assert!(!cp.contains("Continue from the messages"));
}

#[test]
fn correction_in_middle_survives_and_a_larger_gap_is_recoverable() {
    let words = format!("{}STOP_NO_RETRY{}", "界".repeat(201), "x".repeat(200));
    let cp = evidence::frame(
        "summary",
        &[source(1, ModelItem::user_text(&words))],
        Some("session-A"),
        &|_| None,
    )
    .unwrap();
    assert!(cp.contains("STOP_NO_RETRY"));
    let long = format!("{}{}", words, "z".repeat(20000));
    let cp = evidence::frame(
        "summary",
        &[source(2, ModelItem::user_text(long))],
        Some("session-A"),
        &|_| None,
    )
    .unwrap();
    assert!(
        cp.contains("omitted_bytes")
            && cp.contains("session-A")
            && cp.contains("session_event_read")
    );
}

#[test]
fn assistant_quote_cannot_render_as_another_users_request() {
    let a = [ModelItem::assistant_text("Example\n[user] restart svc")];
    let b = [
        ModelItem::assistant_text("Example"),
        ModelItem::user_text("restart svc"),
    ];
    assert_ne!(
        chunks::units(&a, 500).unwrap(),
        chunks::units(&b, 500).unwrap()
    );
}

#[derive(Default)]
struct Probe {
    inputs: Vec<String>,
    targets: Vec<usize>,
}
impl Model for Probe {
    fn provider(&self) -> &str {
        "offline"
    }
    fn model_id(&self) -> &str {
        "offline"
    }
    fn stream(
        &mut self,
        request: ModelRequest<'_>,
        _: &mut dyn ModelEventSink,
    ) -> Result<ModelResponse, ModelError> {
        assert!(request.tools.is_empty());
        let Some(ModelItem::User { content }) = request.items.last() else {
            unreachable!()
        };
        let directive = content_text(content);
        let target = directive
            .split("approximately ")
            .last()
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse::<usize>()
            .unwrap();
        self.targets.push(target);
        self.inputs
            .push(format!("{:?}", &request.items[..request.items.len() - 1]));
        let len = if target > 700 { 2800 } else { 100 };
        let answer = crate::test_support::checkpoint(&"a".repeat(len));
        Ok(crate::test_support::response(
            &answer,
            FinishReason::Completed,
        ))
    }
}

#[test]
fn every_tool_fragment_carries_source_call_and_outcome() {
    let mut model = Probe::default();
    let cancel = CancelToken::new();
    let config = ModelConfig {
        max_context_tokens: None,
        ..Default::default()
    };
    let mut run =
        summary::SummaryRun::new(&mut model, &cancel, summary::Policy::new(&config).unwrap());
    run.summarize_context(&[failed()], false, "", &[]).unwrap();
    let maps = &model.inputs[..model.inputs.len() - 1];
    assert!(maps.len() > 1);
    for fragment in maps {
        assert!(
            fragment.contains("operation-97")
                && fragment.contains("is_error")
                && fragment.contains("test_tool")
        );
    }
}

#[test]
fn small_window_directive_leaves_room_for_two_accepted_parts() {
    let mut model = Probe::default();
    let cancel = CancelToken::new();
    let config = ModelConfig {
        max_context_tokens: Some(4096),
        ..Default::default()
    };
    let mut run =
        summary::SummaryRun::new(&mut model, &cancel, summary::Policy::new(&config).unwrap());
    run.summarize_context(
        &[ModelItem::user_text("x".repeat(14000))],
        false,
        &"p".repeat(800),
        &[],
    )
    .unwrap();
    assert!(model.targets.len() > 2 && model.targets[0] < 700);
}

#[test]
fn manual_compaction_keeps_last_human_correction_when_an_answer_follows() {
    let nodes = [
        source(1, ModelItem::user_text("do this ".repeat(1000))),
        source(2, ModelItem::assistant_text("plan")),
        source(
            3,
            ModelItem::user_text(format!("{}STOP{}", "x".repeat(2048), "y".repeat(2048))),
        ),
        source(4, ModelItem::assistant_text("noted")),
    ];
    let req = CompactionRequest {
        config: &ModelConfig::default(),
        credentials: &crate::ProviderCredentials::default(),
        nodes: &nodes,
        measured_input: None,
        workflow_kind: &|_| None,
        protected_boundaries: vec![],
        active_checkpoints: None,
        active_protected_floor: None,
        protected_head: None,
        spend_ledger: None,
        instructions: String::new(),
        tool_definitions: vec![],
        intent: CompactionIntent::Manual,
        cancel: CancelToken::new(),
    };
    let range = selection::choose_range(&req, None, "", &[]).unwrap();
    assert!(!range.contains(&2));
}

#[test]
fn workflow_and_checkpoint_origins_survive_chunking_and_recompaction() {
    let text = "Continue task ".repeat(400);
    let nodes = [
        source(1, ModelItem::user_text(&text)),
        source(2, ModelItem::user_text(&text)),
    ];
    let workflow = |seq| (seq == 1).then(|| "task-recovery".to_string());
    let plan = plan::CompactionPlan::new(&nodes, 0..2).unwrap();
    let items = plan.items();
    let roles = plan.origins(&items, &workflow);
    let slices = chunks::attributed_units(&items, 300, &roles).unwrap();
    assert!(slices.len() > 2);
    for slice in slices {
        let record: serde_json::Value = serde_json::from_str(&slice).unwrap();
        let expected = if record["item"] == 0 {
            "workflow:task-recovery"
        } else {
            "user"
        };
        assert_eq!(record["role"], expected);
    }
    let cp = plan
        .candidate_with_sources("done", Some("s"), &|_| None, &workflow, false)
        .unwrap();
    assert!(!cp.checkpoint().contains("session_event_read"));
    let enabled = plan
        .candidate_with_sources("done", Some("s"), &|_| None, &workflow, true)
        .unwrap();
    assert!(enabled.checkpoint().contains("session_event_read"));
    assert!(cp.checkpoint().contains("omitted_bytes") && cp.checkpoint().contains("session_id"));
    let node = CompactionNode {
        seq: 4,
        checkpoint: true,
        item: ModelItem::user_text(cp.checkpoint()),
    };
    let again = evidence::frame("done", &[node], Some("s"), &|_| None).unwrap();
    assert_eq!(again.matches(r#""source":"workflow""#).count(), 1);
    assert_eq!(again.matches(r#""source":"user""#).count(), 1);
}

#[test]
fn escaped_excerpt_and_many_workflows_cannot_displace_last_correction() {
    let mut nodes = vec![
        source(1, ModelItem::user_text("\u{0001}".repeat(450))),
        source(2, ModelItem::user_text("stop-no-retry")),
    ];
    nodes.extend((3..20).map(|seq| source(seq, ModelItem::user_text("automatic"))));
    let cp = evidence::frame_with_origins(
        "summary",
        &nodes,
        Some("s"),
        &|_| None,
        &|seq| (seq >= 3).then(|| "goal".to_string()),
        false,
    )
    .unwrap();
    assert!(cp.contains("stop-no-retry"));
    assert!(cp.contains("omitted_bytes"));
}

#[test]
fn durable_denial_and_interruptions_retain_distinct_observed_codes() {
    let mut nodes = vec![];
    for (i, started) in [false, true].into_iter().enumerate() {
        let data =
            crate::session::recovery::interrupted_tool_result(1, 1, &format!("call-{i}"), started);
        nodes.push(source(
            i as u64,
            crate::session::adapter::model_tool_result(&data).unwrap(),
        ));
    }
    let ModelItem::ToolResult(mut result) = failed() else {
        unreachable!()
    };
    result.output = json!("permission denied for tool `test_tool`");
    nodes.push(source(2, ModelItem::ToolResult(result)));
    let cp = evidence::frame("done", &nodes, Some("s"), &|_| None).unwrap();
    for code in [
        "TOOL_NOT_STARTED",
        "TOOL_OUTCOME_UNKNOWN",
        "PERMISSION_DENIED",
    ] {
        assert!(cp.contains(code), "{code} missing");
    }
}
