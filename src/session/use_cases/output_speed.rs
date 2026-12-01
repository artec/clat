//! 从既有 DSH 会话日志单趟折叠的持久化输出速率统计（零新日志格式、重启即恢复）。

use crate::model::Usage;
use crate::session::assistant_stream::stream_timing_bounds;
use crate::session::event::SessionEvent;
use serde_json::{Value, json};

const MAX_RECENT_SAMPLES: usize = 30;
const MIN_GENERATION_MS: i64 = 150;

/// 单次已落盘模型请求的吞吐样本（`tps_tenths` 为 0.1 tok/s 定点数，便于 Eq 比较）。
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct OutputSpeedSample {
    pub(crate) index: u64,
    pub(crate) tps_tenths: u64,
    pub(crate) output_tokens: u64,
    pub(crate) reasoning_tokens: u64,
    pub(crate) duration_ms: u64,
    pub(crate) ttft_ms: Option<u64>,
    pub(crate) model: String,
    pub(crate) timestamp_ms: i64,
}

/// 会话级持久化输出速率汇总，挂接在 `UsageStats` 上随单趟回放与增量追赶自动维护。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct OutputSpeedStats {
    open_step: Option<(Option<u64>, Option<u64>, i64)>,
    pub(crate) request_count: u64,
    pub(crate) total_output_tokens: u64,
    pub(crate) total_reasoning_tokens: u64,
    pub(crate) total_gen_ms: u64,
    pub(crate) peak_tps_tenths: u64,
    pub(crate) latest_tps_tenths: Option<u64>,
    pub(crate) last_ttft_ms: Option<u64>,
    pub(crate) ttft_sum_ms: u64,
    pub(crate) ttft_count: u64,
    pub(crate) recent: Vec<OutputSpeedSample>,
}

impl OutputSpeedStats {
    pub(crate) fn record_step_start(&mut self, event: &SessionEvent) {
        if event.time <= 0 {
            return;
        }
        let turn = event.data.get("turn").and_then(Value::as_u64);
        let step = event.data.get("step").and_then(Value::as_u64);
        self.open_step = Some((turn, step, event.time));
    }

    pub(crate) fn record_assistant(&mut self, event: &SessionEvent, report: &Usage) {
        let step_start = self.take_matching_step_start(event);
        if report.output_tokens == 0 {
            return;
        }
        let (first_output_ms, stream_end_ms) = event
            .data
            .get("stream")
            .and_then(stream_timing_bounds)
            .map_or((None, None), |(first, end)| (first, Some(end)));
        let end_ms = stream_end_ms.or_else(|| (event.time > 0).then_some(event.time));
        let Some(end_ms) = end_ms else {
            return;
        };
        let duration_ms = match (first_output_ms, step_start) {
            (Some(first), _) if end_ms >= first => (end_ms - first).max(MIN_GENERATION_MS) as u64,
            (_, Some(start)) if end_ms >= start => (end_ms - start).max(MIN_GENERATION_MS) as u64,
            _ => return,
        };
        let tps_tenths = round_tps_tenths(report.output_tokens, duration_ms);
        if tps_tenths == 0 {
            return;
        }
        let ttft_ms = match (step_start, first_output_ms) {
            (Some(start), Some(first)) if first >= start => Some((first - start) as u64),
            _ => None,
        };
        let reasoning_tokens = report.reasoning_tokens.unwrap_or(0);
        let model = event
            .data
            .get("message")
            .and_then(|m| m.get("source"))
            .and_then(|s| s.get("model"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();

        self.request_count += 1;
        self.total_output_tokens = self
            .total_output_tokens
            .saturating_add(report.output_tokens);
        self.total_reasoning_tokens = self.total_reasoning_tokens.saturating_add(reasoning_tokens);
        self.total_gen_ms = self.total_gen_ms.saturating_add(duration_ms);
        self.peak_tps_tenths = self.peak_tps_tenths.max(tps_tenths);
        self.latest_tps_tenths = Some(tps_tenths);
        if let Some(ttft) = ttft_ms {
            self.last_ttft_ms = Some(ttft);
            self.ttft_sum_ms = self.ttft_sum_ms.saturating_add(ttft);
            self.ttft_count += 1;
        }
        self.recent.push(OutputSpeedSample {
            index: self.request_count,
            tps_tenths,
            output_tokens: report.output_tokens,
            reasoning_tokens,
            duration_ms,
            ttft_ms,
            model,
            timestamp_ms: end_ms,
        });
        if self.recent.len() > MAX_RECENT_SAMPLES {
            let extra = self.recent.len() - MAX_RECENT_SAMPLES;
            self.recent.drain(0..extra);
        }
    }

    fn take_matching_step_start(&mut self, event: &SessionEvent) -> Option<i64> {
        let (open_turn, open_step, start_ms) = self.open_step.take()?;
        let turn = event.data.get("turn").and_then(Value::as_u64);
        let step = event.data.get("step").and_then(Value::as_u64);
        let turn_ok = open_turn.is_none() || turn.is_none() || open_turn == turn;
        let step_ok = open_step.is_none() || step.is_none() || open_step == step;
        (turn_ok && step_ok).then_some(start_ms)
    }

    pub(crate) fn to_json(&self) -> Value {
        if self.request_count == 0 {
            return Value::Null;
        }
        let avg_tps_tenths = if self.total_gen_ms > 0 && self.total_output_tokens > 0 {
            Some(round_tps_tenths(
                self.total_output_tokens,
                self.total_gen_ms,
            ))
        } else {
            None
        };
        let avg_ttft_ms = (self.ttft_count > 0).then(|| self.ttft_sum_ms / self.ttft_count);
        let requests: Vec<Value> = self
            .recent
            .iter()
            .map(|sample| {
                json!({
                    "index": sample.index,
                    "tps": tenths_to_f64(sample.tps_tenths),
                    "output_tokens": sample.output_tokens,
                    "reasoning_tokens": sample.reasoning_tokens,
                    "duration_ms": sample.duration_ms,
                    "ttft_ms": sample.ttft_ms,
                    "model": sample.model,
                    "timestamp_ms": sample.timestamp_ms,
                })
            })
            .collect();
        json!({
            "request_count": self.request_count,
            "latest_tps": self.latest_tps_tenths.map(tenths_to_f64),
            "peak_tps": tenths_to_f64(self.peak_tps_tenths),
            "avg_tps": avg_tps_tenths.map(tenths_to_f64),
            "last_ttft_ms": self.last_ttft_ms,
            "avg_ttft_ms": avg_ttft_ms,
            "ttft_count": self.ttft_count,
            "total_output_tokens": self.total_output_tokens,
            "total_reasoning_tokens": self.total_reasoning_tokens,
            "total_gen_ms": self.total_gen_ms,
            "requests": requests,
        })
    }
}

fn round_tps_tenths(output_tokens: u64, duration_ms: u64) -> u64 {
    if output_tokens == 0 || duration_ms == 0 {
        return 0;
    }
    let raw = (output_tokens as f64) / (duration_ms as f64 / 1000.0);
    if !raw.is_finite() || raw <= 0.0 {
        return 0;
    }
    if raw >= 100.0 {
        (raw.round() as u64).saturating_mul(10)
    } else {
        (raw * 10.0).round() as u64
    }
}

fn tenths_to_f64(tenths: u64) -> f64 {
    (tenths as f64) / 10.0
}
