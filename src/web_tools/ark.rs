//! VA plan（火山方舟 Agent/Coding Plan）Responses 腿原生搜索执行器。
//!
//! 2026-12-05 负责人令 + 实测（探针留在会话记录里）：plan 数据面的 Chat
//! Completions 腿只认 OpenAI function 工具——`{"type":"web_search"}` 一律
//! `MissingParameter tools.function`；同一端点的 Responses 腿
//! （`{endpoint}/responses`）接受 `{"type":"web_search"}` 并真的在服务端
//! 执行豆包搜索（`usage.tool_usage_details.web_search.doubao` 计数），结果
//! 以 `output[].content[].annotations` 的 `url_citation` 结构化返回
//! （url/title/site_name/publish_time/summary）。
//!
//! 纪律（与 `messages.rs` 同款，INV-WD3/WD5）：
//! - 只取结构化 `url_citation`；回复正文永不当作搜索结果来源。
//! - 无 citation 的响应按 `provider_failed` 严格失败，绝不静默回落
//!   Ceramic。
//! - 端点、模型与凭据随 prepare 快照冻结（INV-WD2），执行期不复核。
//! - 不吃 `PaidCallBudget`：订阅额度内计费，成本 = 一次辅助模型 turn。

use super::config::Snapshot;
use super::provider::validate_url;
use super::*;
use std::collections::BTreeSet;

/// 辅助 turn 的输出上限：只需要结论与引用，不生成长文。
const MAX_OUTPUT_TOKENS: u32 = 1024;

impl WebService {
    pub(super) fn search_ark(
        &self,
        query: &str,
        count: u64,
        snapshot: &Snapshot,
        req_cancel: &CancelToken,
        run_cancel: &CancelToken,
    ) -> Result<Value, WebError> {
        check(req_cancel)?;
        let ark = snapshot
            .ark
            .as_ref()
            .ok_or_else(|| WebError::new("credential_missing"))?;
        let url = format!("{}/responses", ark.endpoint);
        let body = json!({
            "model": ark.model,
            "input": format!("Perform a web search for the query: {query}"),
            "tools": [{"type": "web_search"}],
            "max_output_tokens": MAX_OUTPUT_TOKENS,
        });
        let response = self.consent_execute(
            HttpRequest {
                url: url.clone(),
                method: "POST",
                body: serde_json::to_vec(&body).unwrap(),
                timeout: TIMEOUT,
                consented: Vec::new(),
                headers: vec![
                    ("authorization".into(), format!("Bearer {}", ark.key)),
                    ("content-type".into(), "application/json".into()),
                    ("accept".into(), "application/json".into()),
                    ("user-agent".into(), crate::presets::CLAT_UA.into()),
                ],
            },
            req_cancel,
            run_cancel,
        )?;
        check(req_cancel)?;
        if response.body.len() > MAX_BYTES {
            return Err(WebError::new("too_large"));
        }
        if response.status != 200 {
            // INV-WD5：失败诚实透传，带端点口径，绝不静默降级。
            return Err(WebError::new(match response.status {
                401 => "credential_invalid",
                429 => "rate_limit",
                _ => "provider_failed",
            })
            .detail(format!("HTTP {} at {url}", response.status)));
        }
        let payload: Value = serde_json::from_slice(&response.body)
            .map_err(|_| WebError::new("invalid_response"))?;
        parse_ark_search(&payload, count)
    }
}

/// INV-WD3 结构化只读解析：只认 `url_citation` 注解，无注解严格失败；
/// URL 去重保首现（模型可能多次搜索重复命中）；超出 `count` 截断并在
/// 顶层置 `truncated`。`summary` 作为条目摘录，`publish_time` 作为
/// `published_at`。
pub(super) fn parse_ark_search(payload: &Value, count: u64) -> Result<Value, WebError> {
    let output = payload
        .get("output")
        .and_then(Value::as_array)
        .ok_or_else(|| WebError::new("invalid_response"))?;
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let mut items = Vec::new();
    let mut dropped = false;
    for item in output {
        for part in item["content"].as_array().into_iter().flatten() {
            for cite in part["annotations"].as_array().into_iter().flatten() {
                if cite["type"] != "url_citation" {
                    continue;
                }
                let url = cite["url"]
                    .as_str()
                    .filter(|u| !u.is_empty())
                    .ok_or_else(|| WebError::new("invalid_response"))?;
                validate_url(url)?;
                if !seen.insert(url) {
                    continue;
                }
                if items.len() >= count as usize {
                    dropped = true;
                    continue;
                }
                let title = cite["title"].as_str().unwrap_or("");
                let mut reference = source(url, &title.chars().take(256).collect::<String>());
                reference.published_at = cite["publish_time"]
                    .as_str()
                    .filter(|t| !t.is_empty())
                    .map(str::to_owned);
                let (text, truncated) = bounded(cite["summary"].as_str().unwrap_or(""));
                items.push(json!({"source":reference,"text":text,"truncated":truncated}));
            }
        }
    }
    if items.is_empty() {
        return Err(WebError::new("provider_failed").detail(
            "no url_citation annotation in the Responses payload; \
             the request may not have triggered native web search",
        ));
    }
    let mut result = json!({
        "provider": "ark-search",
        "sources": items,
        "external_untrusted": true,
    });
    if dropped {
        result["truncated"] = json!(true);
    }
    Ok(result)
}
