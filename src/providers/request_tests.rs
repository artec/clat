//! Compare the final JSON produced by each adapter using the same request.
use super::*;
use crate::model::{ModelConfig, ModelItem, ModelOptions, ModelProtocol, ModelProtocol::*};
use crate::tool::{ToolCall, ToolDefinition, ToolEffect, ToolResult};
use serde_json::json;

/// 供跨模块测试复用真实三协议请求构造器，核验最终出站 JSON。
pub(crate) fn build_wire_request_for_test(
    config: &ModelConfig,
    req: ModelRequest<'_>,
) -> Result<Value, ModelError> {
    match config.protocol {
        OpenAiResponses => OpenAiModel::new("", &config.model)?
            .with_extra_body(config.extra_body.clone())
            .request_body(req),
        OpenAiCompatible => {
            OpenAiCompatibleModel::from_runtime_fields(vec![], config)?.request_body(req)
        }
        DeepSeekMessages => deepseek_messages::build_request_body(config, &req),
    }
}

fn request(
    protocol: ModelProtocol,
    extra: Value,
    options: Value,
    items: &[ModelItem],
    allow_tools: bool,
) -> Result<Value, ModelError> {
    let config = ModelConfig {
        protocol,
        model: "model".into(),
        endpoint: "https://example.org/v1".into(),
        extra_body: extra,
        ..Default::default()
    };
    let tools = [ToolDefinition {
        name: "sample".into(),
        description: "Observe".into(),
        strict: true,
        effect: ToolEffect::Read,
        input_schema: json!({"type":"object","properties":{"keys":{"type":"array","minItems":1,"items":{"type":"string"}}}}),
    }];
    let opts = ModelOptions {
        output_limit: Some(256),
        provider_options: options,
        ..Default::default()
    };
    let req = ModelRequest {
        instructions: Some("authentic"),
        items,
        tools: if allow_tools { &tools } else { &[] },
        options: &opts,
        cancel: &CancelToken::new(),
        session_id: None,
    };
    match protocol {
        OpenAiResponses => OpenAiModel::new("", &config.model)?
            .with_extra_body(config.extra_body)
            .request_body(req),
        OpenAiCompatible => {
            OpenAiCompatibleModel::from_runtime_fields(vec![], &config)?.request_body(req)
        }
        DeepSeekMessages => deepseek_messages::build_request_body(&config, &req),
    }
}

#[test]
fn messages_rejects_instruction_and_tool_overrides_before_tombstones() {
    let items = [ModelItem::user_text("request")];
    for (key, value) in [
        ("system", json!("sensitive")),
        ("tools", json!([])),
        ("tools", json!([{"name":"sensitive"}])),
    ] {
        for v in [value, Value::Null] {
            let conflict = json!({(key):v});
            for (config, options) in [(conflict.clone(), json!({})), (json!({}), conflict)] {
                for enabled in [true, false] {
                    let e = request(
                        DeepSeekMessages,
                        config.clone(),
                        options.clone(),
                        &items,
                        enabled,
                    )
                    .unwrap_err()
                    .to_string();
                    assert!(e.contains(key) && !e.contains("sensitive"));
                }
            }
        }
    }
}

#[test]
fn messages_preserves_control_fields_and_legal_extensions() {
    let v = request(
        DeepSeekMessages,
        json!({
            "stream": null, "model": null, "messages": null, "top_p": 0.8,
            "reasoning_effort": "high", "tool_choice": {"type":"auto"}
        }),
        json!({}),
        &[ModelItem::user_text("body")],
        true,
    )
    .unwrap();
    assert_eq!(v["model"], "model");
    assert_eq!(v["stream"], true);
    assert_eq!(v["system"], "authentic");
    assert_eq!(v["messages"][0]["content"][0]["text"], "body");
    assert_eq!(
        v["tools"][0]["input_schema"]["properties"]["keys"]["minItems"],
        1
    );
    assert_eq!(v["top_p"], 0.8);
    assert_eq!(v["output_config"]["effort"], "high");
    assert_eq!(v["tool_choice"]["type"], "auto");
}

#[test]
fn final_wire_budget_cannot_exceed_or_erase_the_fitted_limit() {
    let keys = ["max_tokens", "max_output_tokens", "max_completion_tokens"];
    for route in ModelProtocol::ALL {
        for key in keys {
            for (val, expected) in [(json!(8192), 256), (Value::Null, 256), (json!(128), 128)] {
                let extra = json!({(key):val});
                for (a, b) in [(extra.clone(), json!({})), (json!({}), extra)] {
                    let v = request(route, a, b, &[ModelItem::user_text("hello")], true).unwrap();
                    let wanted = match route {
                        OpenAiResponses => "max_output_tokens",
                        OpenAiCompatible if key == "max_completion_tokens" && !val.is_null() => key,
                        _ => "max_tokens",
                    };
                    assert_eq!(v[wanted], expected, "{route} {key} {val}");
                    assert_eq!(keys.iter().filter(|k| v.get(**k).is_some()).count(), 1);
                }
            }
        }
    }
}

#[test]
fn output_aliases_coexist_with_explicit_tool_policy_and_tool_free_requests() {
    let items = [ModelItem::user_text("current request")];
    for route in ModelProtocol::ALL {
        let key = match route {
            OpenAiResponses => "max_output_tokens",
            OpenAiCompatible => "max_completion_tokens",
            DeepSeekMessages => "max_tokens",
        };
        let mixed = json!({"max_tokens": 8192, "max_completion_tokens": 128});
        let main = request(
            route,
            mixed.clone(),
            json!({"tool_choice":"none"}),
            &items,
            true,
        )
        .unwrap();
        assert_eq!(main[key], 128);
        assert_eq!(main["tool_choice"], "none");
        assert_eq!(main["tools"].as_array().unwrap().len(), 1);
        let summary = request(
            route,
            mixed,
            json!({"max_output_tokens": 64}),
            &items,
            false,
        )
        .unwrap();
        assert_eq!(summary[key], 64);
        assert!(summary.get("tools").is_none());
        assert!(summary.get("tool_choice").is_none());
        for invalid in [json!(0), json!(-1), json!(4294967296_u64), json!("secret")] {
            let err = request(route, json!({(key):invalid}), json!({}), &items, true)
                .unwrap_err()
                .to_string();
            assert!(err.contains(key) && !err.contains("secret"));
        }
    }
    assert!(
        request(
            OpenAiResponses,
            json!({"max_output_tokens":15}),
            json!({}),
            &items,
            true
        )
        .is_err()
    );
}

fn result_body(route: ModelProtocol, error: bool, output: Value) -> Value {
    let items = [
        ModelItem::user_text("inspect"),
        ModelItem::ToolCall(ToolCall {
            id: "call-1".into(),
            name: "sample".into(),
            arguments: json!({"keys":["k"]}),
        }),
        ModelItem::ToolResult(ToolResult {
            call_id: "call-1".into(),
            tool_name: "sample".into(),
            output,
            is_error: error,
            blocks: vec![],
            image_parts: vec![],
        }),
    ];
    request(route, json!({}), json!({}), &items, true).unwrap()
}

#[test]
fn tool_outcomes_keep_original_content_and_error_identity() {
    for route in ModelProtocol::ALL {
        for output in [json!("正文\nSTOP"), json!({"status":"unknown","value":7})] {
            let good = result_body(route, false, output.clone());
            let bad = result_body(route, true, output.clone());
            assert_ne!(good, bad, "{route} lost is_error");
            let original = output
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| output.to_string());
            let (link, body) = match route {
                OpenAiResponses => ("/input/2/call_id", "/input/2/output"),
                OpenAiCompatible => ("/messages/3/tool_call_id", "/messages/3/content"),
                DeepSeekMessages => {
                    assert_eq!(bad["messages"][2]["content"][0]["is_error"], true);
                    (
                        "/messages/2/content/0/tool_use_id",
                        "/messages/2/content/0/content/0/text",
                    )
                }
            };
            assert_eq!(bad.pointer(link).unwrap(), "call-1");
            assert_eq!(good.pointer(body).unwrap(), &original);
            assert!(
                bad.pointer(body)
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .ends_with(&original)
            );
        }
    }
}

#[test]
fn auxiliary_requests_never_require_unavailable_tools() {
    for protocol in ModelProtocol::ALL {
        let c = ModelConfig {
            protocol,
            extra_body: json!({"tool_choice":"required","parallel_tool_calls":true,"top_p":0.82}),
            ..Default::default()
        };
        let x = crate::model::internal_text_config(&c);
        let v = request(
            protocol,
            x.extra_body,
            json!({}),
            &[ModelItem::user_text("sample")],
            false,
        )
        .unwrap();
        for field in ["tool_choice", "parallel_tool_calls", "tools"] {
            assert!(v.get(field).is_none(), "{protocol} {field}");
        }
        assert_eq!(v["top_p"], 0.82);
        assert_eq!(c.extra_body["tool_choice"], "required");
    }
}
