//! Provider-neutral context pressure: configured model window is authoritative.
//! Output is reserved once; no endpoint, error text, or tier cache can change it.
use super::{ModelConfig, ModelItem};
use crate::tool::ToolDefinition;

/// 自动压缩比例封顶（大窗口如 1M 最高至 95%；刻意偏离 DSH 的 80% 固定比例，
/// 见 `docs/research/dsh-compaction-threshold-deviation.md`）。
const MAX_THRESHOLD_PERCENT: u64 = 95;
/// 基于消息可用空间（`W - O`）的渐进安全缓冲比例，兼顾单步工具结果与估算误差。
const HEADROOM_PERCENT: u64 = 6;
const MIN_HEADROOM_TOKENS: u64 = 512;
const MAX_HEADROOM_TOKENS: u64 = 32_768;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ContextBudget {
    pub threshold: u64,
    pub capacity: u64,
    pub retain: u64,
    pub output: u64,
    pub headroom: u64,
}

impl ContextBudget {
    pub fn resolve(config: &ModelConfig) -> Result<Option<Self>, String> {
        let Some(window) = config.max_context_tokens.map(u64::from) else {
            return Ok(None);
        };
        let output = u64::from(config.output_limit.unwrap_or(4096));
        let messages = window.checked_sub(output).ok_or(format!(
            "invalid context capacity: output reserve ({output}) exceeds the model window ({window})"
        ))?;
        let headroom =
            (messages * HEADROOM_PERCENT / 100).clamp(MIN_HEADROOM_TOKENS, MAX_HEADROOM_TOKENS);
        let threshold =
            (window * MAX_THRESHOLD_PERCENT / 100).min(messages.saturating_sub(headroom));
        let retain = messages * 16 / 100;
        if threshold == 0 || retain >= threshold {
            return Err(format!(
                "invalid context capacity (window {window}, output reserve {output}): reduce \
                 output reserve or increase model window"
            ));
        }
        Ok(Some(Self {
            threshold,
            capacity: messages,
            retain,
            output,
            headroom,
        }))
    }

    /// 测试专用：二分反解出使 `budget.threshold >= target_threshold` 的最小窗口值，
    /// 避免测试夹具硬编码 `* 5 / 4` 等旧比例系数。
    #[cfg(test)]
    pub(crate) fn window_for_threshold(target_threshold: u64, output_limit: Option<u32>) -> u32 {
        let output = u64::from(output_limit.unwrap_or(4096));
        let mut lo = output.saturating_add(1).min(u64::from(u32::MAX));
        let mut hi = u64::from(u32::MAX);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let config = ModelConfig {
                max_context_tokens: Some(mid as u32),
                output_limit,
                ..Default::default()
            };
            let ok = Self::resolve(&config)
                .ok()
                .flatten()
                .is_some_and(|budget| budget.threshold >= target_threshold);
            if ok {
                hi = mid;
            } else {
                lo = mid.saturating_add(1);
            }
        }
        lo as u32
    }
}

#[derive(Clone, Debug)]
pub(crate) struct RequestMeasurement {
    pub input: u64,
    pub output: u64,
    pub calibrated: bool,
}
impl RequestMeasurement {
    pub fn new(
        config: &ModelConfig,
        instructions: Option<&str>,
        items: &[ModelItem],
        tools: &[ToolDefinition],
    ) -> Self {
        Self {
            input: super::estimate_request_tokens(instructions, items, tools),
            output: u64::from(config.output_limit.unwrap_or(4096)),
            calibrated: false,
        }
    }
    pub fn total(&self) -> u64 {
        self.input.saturating_add(self.output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase8_budget_scales_and_rejects_invalid_capacity() {
        let mut config = ModelConfig {
            max_context_tokens: Some(4096),
            output_limit: Some(1024),
            ..Default::default()
        };
        let budget = ContextBudget::resolve(&config).unwrap().unwrap();
        assert_eq!(
            (budget.threshold, budget.retain, budget.headroom),
            (2560, 491, 512)
        );
        config.output_limit = Some(4096);
        assert!(ContextBudget::resolve(&config).is_err());
        config.max_context_tokens = None;
        assert!(ContextBudget::resolve(&config).unwrap().is_none());
    }

    #[test]
    fn actual_grok_47_500k_preset_reserves_its_configured_output() {
        let mut config = ModelConfig::default();
        crate::presets::preset_by_id("opencode-grok-4.7")
            .unwrap()
            .apply(&mut config);
        let budget = ContextBudget::resolve(&config).unwrap().unwrap();
        assert_eq!(config.max_context_tokens, Some(500_000));
        assert_eq!(budget.output, 262_144);
        assert_eq!(budget.capacity, 237_856);
    }

    /// All model windows, including non-powers-of-two, obey the same budget.
    /// The window comes from the selected config; it never inherits a
    /// discovery from the previous request.
    #[test]
    fn configured_context_windows_scale_in_both_directions() {
        let mut config = ModelConfig {
            max_context_tokens: Some(1_048_576),
            output_limit: Some(16_384),
            ..Default::default()
        };
        let large = ContextBudget::resolve(&config).unwrap().unwrap();
        for window in [500_000, 262_144, 131_072, 65_536] {
            config.max_context_tokens = Some(window);
            let budget = ContextBudget::resolve(&config).unwrap().unwrap();
            assert_eq!(budget.capacity + budget.output, u64::from(window));
            assert!(budget.threshold <= budget.capacity);
            assert!(budget.retain < budget.threshold);
            assert!(budget.capacity < large.capacity);
        }
        config.max_context_tokens = Some(1_048_576);
        assert_eq!(ContextBudget::resolve(&config).unwrap().unwrap(), large);
    }

    #[test]
    fn headroom_driven_threshold_scales_past_80_percent_and_caps_at_95_percent() {
        let resolve = |window: u32, output: u32| {
            let config = ModelConfig {
                max_context_tokens: Some(window),
                output_limit: Some(output),
                ..Default::default()
            };
            ContextBudget::resolve(&config).unwrap().unwrap()
        };

        // 128K (O=16K)：安全留足输出与缓冲，约 82.2%。
        let w128 = resolve(131_072, 16_384);
        assert_eq!(w128.headroom, 6_881);
        assert_eq!(w128.threshold, 107_807);

        // 262K (O=16K)：余量驱动约 88.1%，不再被旧 80% 截断。
        let w262 = resolve(262_144, 16_384);
        assert_eq!(w262.headroom, 14_745);
        assert_eq!(w262.threshold, 231_015);
        assert!(w262.threshold > 262_144 * 4 / 5);

        // 1M (O=16K)：安全缓冲封顶 32K，精确触达 95% 比例上限。
        let w1m_16k = resolve(1_048_576, 16_384);
        assert_eq!(w1m_16k.headroom, 32_768);
        assert_eq!(w1m_16k.threshold, 1_048_576 * 95 / 100);

        // 1M (O=32K)：余量驱动 93.8%，留出 32K 输出 + 32K 缓冲共 64K 空间。
        let w1m_32k = resolve(1_048_576, 32_768);
        assert_eq!(w1m_32k.headroom, 32_768);
        assert_eq!(w1m_32k.threshold, 1_048_576 - 32_768 - 32_768);
    }
}
