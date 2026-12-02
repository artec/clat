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
        let snapshot = self.workbench_snapshot()?;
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
        let route_key = crate::model::model_route_key(&config.protocol.to_string(), &config.model);
        let output_speed = active_usage
            .as_ref()
            .map(|usage| usage.output_speed.to_json())
            .unwrap_or(Value::Null);
        // 弹窗“最近一次请求”严格归属当前模型路由，避免切换模型后串台展示旧路由数据。
        let last_request = active_usage
            .as_ref()
            .and_then(|usage| usage.route_last_requests.get(&route_key))
            .map(crate::wire::usage_to_json);
        let route = snapshot.route_usage.as_ref().map(|usage| {
            let mut json = crate::wire::usage_to_json(usage);
            if usage.cached_input_tokens.is_some()
                && let Some(eligible) = active_usage
                    .as_ref()
                    .and_then(|stats| stats.route_cache_eligible_input.get(&route_key))
                    .copied()
                && let Some(obj) = json.as_object_mut()
            {
                obj.insert(
                    "cache_rate_input_tokens".into(),
                    serde_json::json!(eligible),
                );
            }
            json
        });
        Ok(serde_json::json!({
            "compaction_recommended":recommended,
            "context":estimate.map(|value|serde_json::json!({"used":value.input_estimate,
                "capacity":config.max_context_tokens,
                "compaction_threshold":budget.map(|b|b.threshold),
                "output_reserve":value.output_reserve_estimate,
                "estimated":true,"calibrated":value.input_calibrated})),
            "last_request":last_request,
            "route":route,
            "output_speed": output_speed,
            "allowance":super::console_quota::console_provider(&config.endpoint)
                .map(|_| Self::console_allowance_or_unsupported(self))
                .or_else(|| self.monitor.as_ref().map(|monitor| monitor.allowance(&config,&credentials))),
        }))
    }
}
