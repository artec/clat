use super::*;
use crate::model::ModelOptions;
use crate::tool::{ToolDefinition, ToolEffect};

fn body(
    endpoint: &str,
    thinking: Value,
    options: Value,
    tools: bool,
    items: &[ModelItem],
) -> Value {
    let config = ModelConfig {
        endpoint: endpoint.into(),
        extra_body: json!({"thinking": thinking}),
        ..Default::default()
    };
    let model = OpenAiCompatibleModel::from_runtime_fields(vec![], &config).unwrap();
    let definitions = [ToolDefinition {
        name: "read".into(),
        description: "Read a file".into(),
        input_schema: json!({"type":"object"}),
        effect: ToolEffect::Read,
        strict: false,
    }];
    model
        .request_body(ModelRequest {
            instructions: Some("stable system"),
            items,
            tools: if tools { &definitions } else { &[] },
            options: &ModelOptions {
                provider_options: options,
                ..Default::default()
            },
            cancel: &CancelToken::new(),
            session_id: None,
        })
        .unwrap()
}

fn history() -> Vec<ModelItem> {
    vec![
        ModelItem::user_text("first"),
        ModelItem::assistant_with_reasoning("answer", Some("exact reasoning\n  unchanged".into())),
        ModelItem::user_text("next"),
    ]
}

#[test]
fn cache_replay_deepseek_keeps_plain_answer_reasoning_with_tools() {
    let request = body(
        "https://api.deepseek.com",
        json!({"type":"enabled"}),
        json!({}),
        true,
        &history(),
    );
    assert_eq!(
        request["messages"][2]["reasoning_content"],
        "exact reasoning\n  unchanged"
    );
}

#[test]
fn cache_replay_glm_preserved_thinking_includes_plain_answers_without_tools() {
    let request = body(
        "https://open.bigmodel.cn/api/coding/paas/v4",
        json!({"type":"enabled","clear_thinking":false}),
        json!({}),
        false,
        &history(),
    );
    assert_eq!(
        request["messages"][2]["reasoning_content"],
        "exact reasoning\n  unchanged"
    );
}

#[test]
fn cache_replay_uses_effective_options_and_keeps_unknown_endpoints_conservative() {
    for (endpoint, thinking, options, tools) in [
        (
            "https://api.deepseek.com",
            json!({"type":"enabled"}),
            json!({}),
            false,
        ),
        (
            "https://open.bigmodel.cn/api/paas/v4",
            json!({"clear_thinking":false}),
            json!({"thinking":{"clear_thinking":true}}),
            true,
        ),
        (
            "https://example.test",
            json!({"clear_thinking":false}),
            json!({}),
            true,
        ),
    ] {
        let request = body(endpoint, thinking, options, tools, &history());
        assert!(request["messages"][2].get("reasoning_content").is_none());
    }
}

#[test]
fn cache_replay_append_only_history_preserves_prior_message_prefix() {
    let mut items = history();
    items.pop();
    let first = body(
        "https://api.deepseek.com",
        json!({"type":"enabled"}),
        json!({}),
        true,
        &items,
    );
    items.push(ModelItem::user_text("next"));
    let next = body(
        "https://api.deepseek.com",
        json!({"type":"enabled"}),
        json!({}),
        true,
        &items,
    );
    let prefix = first["messages"].as_array().unwrap();
    assert_eq!(
        &next["messages"].as_array().unwrap()[..prefix.len()],
        prefix
    );
    assert_eq!(first["tools"], next["tools"]);
}

#[test]
fn cache_replay_coding_default_and_explicit_standard_endpoint_opt_in() {
    for (endpoint, thinking) in [
        ("https://open.bigmodel.cn/api/coding/paas/v4", json!({})),
        ("https://api.z.ai/api/coding/paas/v4", json!({})),
        (
            "https://api.z.ai/api/paas/v4",
            json!({"clear_thinking":false}),
        ),
    ] {
        let request = body(endpoint, thinking, json!({}), false, &history());
        assert_eq!(
            request["messages"][2]["reasoning_content"],
            "exact reasoning\n  unchanged"
        );
    }
}

#[test]
fn cache_replay_does_not_fabricate_missing_reasoning_or_match_lookalike_hosts() {
    let items = [
        ModelItem::user_text("hi"),
        ModelItem::assistant_text("answer"),
    ];
    let request = body(
        "https://api.deepseek.com",
        json!({}),
        json!({}),
        true,
        &items,
    );
    assert!(request["messages"][2].get("reasoning_content").is_none());
    let request = body(
        "https://api.deepseek.com.example.test",
        json!({}),
        json!({}),
        true,
        &history(),
    );
    assert!(request["messages"][2].get("reasoning_content").is_none());
}

#[test]
fn runtime_snapshot_preserves_chat_completion_history_and_tools() {
    let config = ModelConfig::default();
    let model = OpenAiCompatibleModel::from_runtime_fields(vec![], &config).unwrap();
    let mut items = vec![ModelItem::user_text("first")];
    let tools = [crate::tool::ToolDefinition {
        name: "echo".into(),
        description: "Echo input".into(),
        input_schema: json!({"type":"object"}),
        effect: crate::tool::ToolEffect::Pure,
        strict: true,
    }];
    let request = |items: &[ModelItem], tail| {
        model
            .request_body(ModelRequest {
                instructions: Some("stable system"),
                items,
                tools: &tools,
                options: &ModelOptions {
                    request_tail: Some(tail),
                    ..Default::default()
                },
                cancel: &CancelToken::new(),
                session_id: None,
            })
            .unwrap()
    };
    let first_tail = super::super::runtime_tail_fixture(false);
    let first = request(&items, first_tail.clone());
    items.extend([
        ModelItem::assistant_text("answer"),
        ModelItem::user_text("next"),
    ]);
    let next_tail = super::super::runtime_tail_fixture(true);
    let next = request(&items, next_tail.clone());
    assert_eq!(first["tools"].to_string(), next["tools"].to_string());
    let first = first["messages"].as_array().unwrap();
    let next = next["messages"].as_array().unwrap();
    assert_eq!(
        serde_json::to_vec(&first[..2]).unwrap(),
        serde_json::to_vec(&next[..2]).unwrap()
    );
    assert_eq!(first[2], json!({"role":"user","content":first_tail}));
    assert_eq!(next[4], json!({"role":"user","content":next_tail}));
    assert!(next.iter().all(|item| !item.to_string().contains("FIRST_")));
}

#[test]
fn request_prefix_stays_stable_at_messages_one_and_sends_prompt_cache_key_only_for_openai_host() {
    let prefix = super::super::runtime_prefix_fixture(false);
    let openai_config = ModelConfig {
        endpoint: "https://api.openai.com/v1".into(),
        ..Default::default()
    };
    let openai_model = OpenAiCompatibleModel::from_runtime_fields(vec![], &openai_config).unwrap();
    let mut items = vec![ModelItem::user_text("first")];
    let first = openai_model
        .request_body(ModelRequest {
            instructions: Some("stable system"),
            items: &items,
            tools: &[],
            options: &ModelOptions {
                request_prefix: Some(prefix.clone()),
                request_tail: Some(super::super::runtime_tail_fixture(false)),
                ..Default::default()
            },
            cancel: &CancelToken::new(),
            session_id: Some("sess-cache-2"),
        })
        .unwrap();
    assert_eq!(first["prompt_cache_key"], "sess-cache-2");
    assert_eq!(first["messages"][0]["role"], "system");
    assert_eq!(
        first["messages"][1],
        json!({"role":"user","content":prefix})
    );
    assert_eq!(
        first["messages"][2],
        json!({"role":"user","content":"first"})
    );

    items.extend([
        ModelItem::assistant_text("answer"),
        ModelItem::user_text("second"),
    ]);
    let next = openai_model
        .request_body(ModelRequest {
            instructions: Some("stable system"),
            items: &items,
            tools: &[],
            options: &ModelOptions {
                request_prefix: Some(prefix.clone()),
                request_tail: Some(super::super::runtime_tail_fixture(true)),
                provider_options: json!({"prompt_cache_key": "override-key"}),
                ..Default::default()
            },
            cancel: &CancelToken::new(),
            session_id: Some("sess-cache-2"),
        })
        .unwrap();
    assert_eq!(next["prompt_cache_key"], "override-key");
    let first_msgs = first["messages"].as_array().unwrap();
    let next_msgs = next["messages"].as_array().unwrap();
    assert_eq!(
        serde_json::to_vec(&first_msgs[..3]).unwrap(),
        serde_json::to_vec(&next_msgs[..3]).unwrap()
    );

    // 第三方端点不附加 OpenAI 专属字段 prompt_cache_key，避免触发兼容层严格校验拒绝。
    let third_party = OpenAiCompatibleModel::from_runtime_fields(
        vec![],
        &ModelConfig {
            endpoint: "https://api.deepseek.com".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let ds_body = third_party
        .request_body(ModelRequest {
            instructions: Some("stable system"),
            items: &items,
            tools: &[],
            options: &ModelOptions {
                request_prefix: Some(prefix),
                ..Default::default()
            },
            cancel: &CancelToken::new(),
            session_id: Some("sess-cache-2"),
        })
        .unwrap();
    assert!(ds_body.get("prompt_cache_key").is_none());
}

#[test]
fn consecutive_textless_tool_steps_preserve_prior_wire_prefix_byte_for_byte() {
    let call_a = crate::tool::ToolCall {
        id: "call-a".into(),
        name: "read".into(),
        arguments: json!({"path":"a.rs"}),
    };
    let res_a = crate::tool::ToolResult {
        call_id: "call-a".into(),
        tool_name: "read".into(),
        output: json!({"content":"alpha"}),
        is_error: false,
        blocks: vec![],
        image_parts: vec![],
    };
    let call_b = crate::tool::ToolCall {
        id: "call-b".into(),
        name: "read".into(),
        arguments: json!({"path":"b.rs"}),
    };
    let res_b = crate::tool::ToolResult {
        call_id: "call-b".into(),
        tool_name: "read".into(),
        output: json!({"content":"beta"}),
        is_error: false,
        blocks: vec![],
        image_parts: vec![],
    };
    // Step 1（完成第 1 步无正文工具调用后发出）
    let step1_items = vec![
        ModelItem::user_text("inspect"),
        ModelItem::assistant_with_reasoning("", None),
        ModelItem::ToolCall(call_a.clone()),
        ModelItem::ToolResult(res_a.clone()),
    ];
    let step1 = body(
        "https://api.deepseek.com",
        json!({}),
        json!({}),
        true,
        &step1_items,
    );
    // Step 2（完成第 2 步无正文工具调用后发出）
    let step2_items = vec![
        ModelItem::user_text("inspect"),
        ModelItem::assistant_with_reasoning("", None),
        ModelItem::ToolCall(call_a),
        ModelItem::ToolResult(res_a),
        ModelItem::assistant_with_reasoning("", None),
        ModelItem::ToolCall(call_b),
        ModelItem::ToolResult(res_b),
    ];
    let step2 = body(
        "https://api.deepseek.com",
        json!({}),
        json!({}),
        true,
        &step2_items,
    );
    let step1_msgs = step1["messages"].as_array().unwrap();
    let step2_msgs = step2["messages"].as_array().unwrap();
    // 第 2 步的前缀必须与第 1 步全部 messages 逐字节一致，两步工具调用必须拆成两条独立 assistant 消息。
    assert_eq!(step1_msgs.len(), 4);
    assert_eq!(step2_msgs.len(), 6);
    assert_eq!(
        serde_json::to_vec(step1_msgs).unwrap(),
        serde_json::to_vec(&step2_msgs[..step1_msgs.len()]).unwrap()
    );
}
