//! Numeric-only read surface. No context text, provider config or credentials.
use super::*;

#[cfg(test)]
#[path = "capacity_surface_tests.rs"]
mod capacity_surface_tests;
impl TrustedProjectApplication {
    fn console_allowance_or_unsupported(
        app: &TrustedProjectApplication,
    ) -> crate::providers::ProviderAllowance {
        app.console_allowance()
            .unwrap_or_else(|| crate::providers::ProviderAllowance {
                status: "unsupported".into(),
                updated_at: None,
                items: Vec::new(),
                auth: None,
            })
    }

    pub fn conversation_stats(&self) -> Result<Value, ApplicationError> {
        let (config, credentials) = self.model_state()?;
        let estimate = self.context_snapshot().ok();
        let recommended = if let Some(estimate) = &estimate {
            let nodes = self
                .sessions
                .surface_nodes()
                .map_err(|error| ApplicationError::new(error.to_string()))?;
            let nodes: Vec<_> = nodes
                .into_iter()
                .map(|(seq, item)| crate::plugins::services::CompactionNode {
                    seq,
                    item,
                    checkpoint: false,
                })
                .collect();
            self.compactor.is_some()
                && config.is_configured()
                && !self.sessions.is_read_only()
                && crate::plugins::compaction_recommended(
                    &config,
                    estimate.input_estimate,
                    &nodes,
                    self.sessions.last_system_head().map(|(seq, _)| seq),
                )
        } else {
            false
        };
        let budget = crate::model::ContextBudget::resolve(&config).ok().flatten();
        let active_usage = self.sessions.active_usage().ok();
        let output_speed = active_usage
            .as_ref()
            .map(|usage| usage.output_speed.to_json())
            .unwrap_or(Value::Null);
        let (last_request, route, session) = active_usage
            .as_ref()
            .map(|usage| usage_stats_json(usage, &config))
            .unwrap_or((None, None, None));
        Ok(serde_json::json!({
            "compaction_recommended":recommended,
            "compaction_count":active_usage.as_ref().map(|usage| usage.compaction_count),
            "context":estimate.map(|value|serde_json::json!({"used":value.input_estimate,
                "capacity":config.max_context_tokens,
                "compaction_threshold":budget.map(|b|b.threshold),
                "output_reserve":value.output_reserve_estimate,
                "breakdown": {
                    "history":value.history_estimate,
                    "image_tokens":value.image_token_estimate,
                    "base_prompt":value.base_prompt_estimate,
                    "plan_policy":value.plan_policy_estimate,
                    "goal_policy":value.goal_policy_estimate,
                    "task_policy":value.task_policy_estimate,
                    "tool_schemas":value.tool_schemas_estimate,
                    "project_instructions":value.project_instructions_estimate,
                    "skill_catalog":value.skill_catalog_estimate,
                    "invoked_skill":value.invoked_skill_estimate,
                    "runtime_context":value.runtime_context_estimate,
                },
                "estimated":true,"calibrated":value.input_calibrated})),
            "last_request":last_request,
            "route":route,
            "session":session,
            "output_speed": output_speed,
            "allowance":super::console_quota::console_provider(&config.endpoint)
                .map(|_| Self::console_allowance_or_unsupported(self))
                .or_else(|| self.monitor.as_ref().map(|monitor| monitor.allowance(&config,&credentials))),
        }))
    }
}

/// 组装上下文弹框的三层用量视图（方案 A）：
/// - `last_request`：本会话最近一次请求（附来源 `model`，换模型仍可见且绝不串台）；
/// - `route`：当前模型路由累计（支持 DSH 异构 provider 唯一回退，附精确缓存分母）；
/// - `session`：本会话跨模型全量累计（与全会话速率仪表盘对称）。
fn usage_stats_json(
    usage: &crate::session::use_cases::UsageStats,
    config: &crate::ModelConfig,
) -> (Option<Value>, Option<Value>, Option<Value>) {
    let last_request = usage.last_request.as_ref().map(|report| {
        let mut json = crate::wire::usage_to_json(report);
        if let Some(model) = &usage.last_request_model
            && let Some(obj) = json.as_object_mut()
        {
            obj.insert("model".into(), serde_json::json!(model));
        }
        json
    });
    let route = usage
        .route_bucket_for(&config.protocol.to_string(), &config.model)
        .map(|(matched_key, bucket)| {
            let mut json = crate::wire::usage_to_json(bucket);
            if bucket.cached_input_tokens.is_some()
                && let Some(eligible) = usage.route_cache_eligible_input.get(&matched_key).copied()
                && let Some(obj) = json.as_object_mut()
            {
                obj.insert(
                    "cache_rate_input_tokens".into(),
                    serde_json::json!(eligible),
                );
            }
            json
        });
    let session = (usage.session.input_tokens > 0 || usage.session.output_tokens > 0).then(|| {
        let mut json = crate::wire::usage_to_json(&usage.session);
        if usage.session.cached_input_tokens.is_some()
            && let Some(obj) = json.as_object_mut()
        {
            obj.insert(
                "cache_rate_input_tokens".into(),
                serde_json::json!(usage.session_cache_eligible_input),
            );
        }
        json
    });
    (last_request, route, session)
}
