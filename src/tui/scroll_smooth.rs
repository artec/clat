//! 鼠标滚轮与触摸板平滑滚动归一化器（参考 Grok `input/mouse.rs` 设计）：
//! - 按终端与复用器归一化事件密度（Ghostty/Terminal/Kitty 等 3 事件/刻度 vs iTerm2/WezTerm/tmux 1 事件/刻度）
//! - 触摸板亚行浮点累积（慢滑 1 行 1 行细腻推进，余数跨微手势保留）
//! - 60fps（16ms）固定重绘节拍 + 单帧位移上限 + 抬指渐进减速收尾（coast drain）
//! - 滚动间隔自适应加速（过滤 < 6ms 的终端合批抖动）与反向瞬间清零。

use std::collections::VecDeque;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const STREAM_GAP: Duration = Duration::from_millis(80);
const REDRAW_CADENCE: Duration = Duration::from_millis(16);
const DEFAULT_EVENTS_PER_TICK: u16 = 3;
const WHEEL_TICK_DETECT_MAX: Duration = Duration::from_millis(12);
const WHEEL_LIKE_MAX_DURATION: Duration = Duration::from_millis(200);
const MIN_DELTA_PER_FLUSH: i32 = 6;
const ACCEL_MIN_INTERVAL_MS: f32 = 6.0;
const ACCEL_INTERVAL_FAST_MS: f32 = 8.0;
const ACCEL_INTERVAL_MEDIUM_MS: f32 = 20.0;
const ACCEL_MULTIPLIER_BASE: f32 = 1.0;
const ACCEL_MULTIPLIER_MEDIUM: f32 = 1.6;
const ACCEL_MULTIPLIER_FAST: f32 = 2.5;
const TRACKPAD_ACCEL_MAX: f32 = 3.0;
const TRACKPAD_DETECT_MAX_INTERVAL_MS: f32 = 30.0;
const ACCEL_HISTORY_SIZE: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ScrollDirection {
    Up,
    Down,
}

impl ScrollDirection {
    fn sign(self) -> i32 {
        match self {
            Self::Up => -1,
            Self::Down => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ScrollTarget {
    Conversation,
    Viewer,
    Workbench,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TerminalScrollProfile {
    pub(super) events_per_tick: u16,
    pub(super) vscode_embed: bool,
}

impl TerminalScrollProfile {
    pub(super) fn detect() -> Self {
        static PROFILE: OnceLock<TerminalScrollProfile> = OnceLock::new();
        *PROFILE.get_or_init(|| {
            let term_program = std::env::var("TERM_PROGRAM").unwrap_or_default();
            let term = std::env::var("TERM").unwrap_or_default();
            let has_mux = std::env::var_os("TMUX").is_some()
                || std::env::var_os("ZELLIJ").is_some()
                || std::env::var_os("STY").is_some()
                || std::env::var_os("HERDR_PANE_ID").is_some();
            let has_iterm = std::env::var_os("ITERM_SESSION_ID").is_some();
            let has_wezterm = std::env::var_os("WEZTERM_EXECUTABLE").is_some();
            detect_profile_from(&term_program, &term, has_mux, has_iterm, has_wezterm)
        })
    }
}

pub(super) fn detect_profile_from(
    term_program: &str,
    term: &str,
    has_mux: bool,
    has_iterm: bool,
    has_wezterm: bool,
) -> TerminalScrollProfile {
    // 复用器会重编码 SGR 鼠标流，不能假设外层终端的 3 事件/刻度。
    if has_mux {
        return TerminalScrollProfile {
            events_per_tick: 1,
            vscode_embed: false,
        };
    }
    let lower = term_program.to_ascii_lowercase();
    if lower.contains("vscode") || lower.contains("cursor") || lower.contains("windsurf") {
        return TerminalScrollProfile {
            events_per_tick: 1,
            vscode_embed: true,
        };
    }
    if has_iterm
        || has_wezterm
        || lower.contains("iterm")
        || lower.contains("wezterm")
        || lower == "zed"
        || term.to_ascii_lowercase().contains("wezterm")
    {
        return TerminalScrollProfile {
            events_per_tick: 1,
            vscode_embed: false,
        };
    }
    TerminalScrollProfile {
        events_per_tick: DEFAULT_EVENTS_PER_TICK,
        vscode_embed: false,
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct ScrollConfig {
    events_per_tick: u16,
    lines_per_tick: u16,
    viewport_height: u16,
    accel_interval_fast_ms: f32,
    accel_interval_medium_ms: f32,
    trackpad_detect_max_interval_ms: f32,
}

impl ScrollConfig {
    pub(super) fn from_profile(
        profile: TerminalScrollProfile,
        wheel_rows: usize,
        viewport_height: u16,
    ) -> Self {
        let (fast, medium, detect) = if profile.vscode_embed {
            (25.0, 50.0, 60.0)
        } else {
            (
                ACCEL_INTERVAL_FAST_MS,
                ACCEL_INTERVAL_MEDIUM_MS,
                TRACKPAD_DETECT_MAX_INTERVAL_MS,
            )
        };
        Self {
            events_per_tick: profile.events_per_tick.max(1),
            lines_per_tick: (wheel_rows.clamp(1, 12)) as u16,
            viewport_height,
            accel_interval_fast_ms: fast,
            accel_interval_medium_ms: medium,
            trackpad_detect_max_interval_ms: detect,
        }
    }

    fn flush_cap(self) -> i32 {
        (i32::from(self.viewport_height) / 2).max(MIN_DELTA_PER_FLUSH)
    }

    fn trackpad_line_rate(self) -> f32 {
        f32::from(self.lines_per_tick.max(1)) / f32::from(DEFAULT_EVENTS_PER_TICK)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StreamKind {
    Unknown,
    Wheel,
    Trackpad,
}

#[derive(Clone, Debug)]
struct ScrollStream {
    target: ScrollTarget,
    start: Instant,
    last: Instant,
    direction: ScrollDirection,
    event_count: usize,
    accumulated_events: i32,
    applied_lines: i32,
    config: ScrollConfig,
    kind: StreamKind,
    just_promoted: bool,
    interval_history: VecDeque<f32>,
    interval_sum: f32,
    accel_weighted_events: f32,
    events_at_flush: usize,
    coast_spent: i32,
}

impl ScrollStream {
    fn new(
        now: Instant,
        target: ScrollTarget,
        direction: ScrollDirection,
        config: ScrollConfig,
    ) -> Self {
        Self {
            target,
            start: now,
            last: now,
            direction,
            event_count: 0,
            accumulated_events: 0,
            applied_lines: 0,
            config,
            kind: StreamKind::Unknown,
            just_promoted: false,
            interval_history: VecDeque::with_capacity(ACCEL_HISTORY_SIZE),
            interval_sum: 0.0,
            accel_weighted_events: 0.0,
            events_at_flush: 0,
            coast_spent: 0,
        }
    }

    fn push_event(&mut self, now: Instant, direction: ScrollDirection) {
        let interval_ms = now.saturating_duration_since(self.last).as_secs_f32() * 1000.0;
        if self.event_count > 0 && interval_ms >= ACCEL_MIN_INTERVAL_MS {
            self.interval_history.push_back(interval_ms);
            self.interval_sum += interval_ms;
            if self.interval_history.len() > ACCEL_HISTORY_SIZE
                && let Some(old) = self.interval_history.pop_front()
            {
                self.interval_sum -= old;
            }
        }
        self.last = now;
        self.direction = direction;
        self.event_count = self.event_count.saturating_add(1);
        self.accumulated_events = self.accumulated_events.saturating_add(direction.sign());
        // 仅在确认为触摸板流后叠加间隔加速，保证 Unknown → Trackpad 晋升瞬间位移严格连续无突跳。
        let weight = if self.is_confirmed_trackpad() {
            self.interval_accel()
        } else {
            ACCEL_MULTIPLIER_BASE
        };
        self.accel_weighted_events += direction.sign() as f32 * weight;
        if self.is_confirmed_trackpad() {
            self.clamp_trackpad_demand();
        }
    }

    fn clamp_trackpad_demand(&mut self) {
        let rate = self.config.trackpad_line_rate();
        if rate <= f32::EPSILON {
            return;
        }
        let raw_lines = self.accumulated_events.abs() as f32 * rate;
        let honorable = (self.applied_lines.abs() + self.config.flush_cap()) as f32;
        let ceiling = raw_lines.max(honorable);
        if self.accel_weighted_events.abs() * rate > ceiling {
            self.accel_weighted_events = self.accel_weighted_events.signum() * ceiling / rate;
        }
    }

    fn avg_interval_ms(&self) -> Option<f32> {
        (!self.interval_history.is_empty())
            .then(|| self.interval_sum / self.interval_history.len() as f32)
    }

    fn interval_accel(&self) -> f32 {
        let Some(avg) = self.avg_interval_ms() else {
            return ACCEL_MULTIPLIER_BASE;
        };
        let fast = self.config.accel_interval_fast_ms;
        let medium = self.config.accel_interval_medium_ms;
        let raw = if avg <= fast {
            ACCEL_MULTIPLIER_FAST
        } else if avg <= medium {
            let t = (avg - fast) / (medium - fast);
            ACCEL_MULTIPLIER_FAST + t * (ACCEL_MULTIPLIER_MEDIUM - ACCEL_MULTIPLIER_FAST)
        } else {
            ACCEL_MULTIPLIER_BASE
        };
        raw.clamp(ACCEL_MULTIPLIER_BASE, TRACKPAD_ACCEL_MAX)
    }

    fn maybe_promote_kind(&mut self, now: Instant) {
        if self.kind != StreamKind::Unknown {
            return;
        }
        let ept = usize::from(self.config.events_per_tick.max(1));
        if ept <= 1
            && self.event_count > 2
            && self
                .avg_interval_ms()
                .is_some_and(|avg| avg < self.config.trackpad_detect_max_interval_ms)
        {
            self.kind = StreamKind::Trackpad;
            return;
        }
        if ept >= 2 && self.event_count >= ept {
            if now.saturating_duration_since(self.start) <= WHEEL_TICK_DETECT_MAX {
                self.kind = StreamKind::Wheel;
                self.just_promoted = true;
            } else {
                // 超过滚轮单刻度瞬时阈值后持续到达 → 确认为触摸板滑动，开启速度自适应加速。
                self.kind = StreamKind::Trackpad;
            }
        }
    }

    fn finalize_kind(&mut self) {
        if self.kind != StreamKind::Unknown {
            return;
        }
        let duration = self.last.saturating_duration_since(self.start);
        if self.config.events_per_tick <= 1
            && self.event_count <= 2
            && duration <= WHEEL_LIKE_MAX_DURATION
        {
            self.kind = StreamKind::Wheel;
        } else {
            self.kind = StreamKind::Trackpad;
        }
    }

    fn limit_finalize_reprice(&mut self, desired_before: f32, carry_lines: f32) {
        if !self.is_confirmed_trackpad() {
            return;
        }
        let rate = self.config.trackpad_line_rate();
        if rate > f32::EPSILON && self.desired_lines_f32(carry_lines).abs() > desired_before.abs() {
            self.accel_weighted_events = (desired_before - carry_lines) / rate;
        }
    }

    fn is_confirmed_trackpad(&self) -> bool {
        self.kind == StreamKind::Trackpad
    }

    fn is_wheel_like(&self) -> bool {
        self.kind == StreamKind::Wheel
            || (self.kind == StreamKind::Unknown && self.config.events_per_tick <= 1)
    }

    fn desired_lines_f32(&self, carry_lines: f32) -> f32 {
        let lpt = f32::from(self.config.lines_per_tick.max(1));
        if self.is_confirmed_trackpad() {
            self.accel_weighted_events * self.config.trackpad_line_rate() + carry_lines
        } else {
            let ept = f32::from(self.config.events_per_tick.max(1));
            self.accumulated_events as f32 * (lpt / ept)
                + if self.config.events_per_tick > 1 {
                    carry_lines
                } else {
                    0.0
                }
        }
    }

    fn coasting(&self) -> bool {
        self.event_count == self.events_at_flush
    }

    fn effective_pending(&self, carry_lines: f32) -> i32 {
        let mut desired = self.desired_lines_f32(carry_lines).trunc() as i32;
        if self.is_wheel_like() && desired == 0 && self.accumulated_events != 0 {
            desired = self.accumulated_events.signum();
        }
        let mut delta = desired - self.applied_lines;
        if self.accumulated_events > 0 {
            delta = delta.max(0);
        } else if self.accumulated_events < 0 {
            delta = delta.min(0);
        }
        delta
    }

    fn flushable_now(&self, carry_lines: f32) -> i32 {
        let pending = self.effective_pending(carry_lines);
        let cap = self.config.flush_cap();
        let magnitude = if self.coasting() {
            let floor = i32::from(self.config.lines_per_tick.max(1)).min(2);
            let taper = (pending.abs() / 2).max(floor);
            pending
                .abs()
                .min(taper)
                .min((cap - self.coast_spent).max(0))
        } else {
            pending.abs().min(cap)
        };
        pending.signum() * magnitude
    }
}

#[derive(Debug)]
pub(super) struct SmoothScroll {
    stream: Option<ScrollStream>,
    last_redraw_at: Instant,
    carry_lines: f32,
    carry_direction: Option<ScrollDirection>,
}

impl Default for SmoothScroll {
    fn default() -> Self {
        Self::new_at(Instant::now())
    }
}

impl SmoothScroll {
    pub(super) fn new_at(now: Instant) -> Self {
        Self {
            stream: None,
            last_redraw_at: now.checked_sub(REDRAW_CADENCE).unwrap_or(now),
            carry_lines: 0.0,
            carry_direction: None,
        }
    }

    pub(super) fn cancel(&mut self) {
        self.stream = None;
        self.carry_lines = 0.0;
        self.carry_direction = None;
    }

    pub(super) fn on_event(
        &mut self,
        target: ScrollTarget,
        direction: ScrollDirection,
        config: ScrollConfig,
    ) -> i32 {
        self.on_event_at(Instant::now(), target, direction, config)
    }

    pub(super) fn on_event_at(
        &mut self,
        now: Instant,
        target: ScrollTarget,
        direction: ScrollDirection,
        config: ScrollConfig,
    ) -> i32 {
        let mut lines = 0;
        if let Some(mut stream) = self.stream.take() {
            let gap = now.saturating_duration_since(stream.last);
            if stream.target != target {
                // 切换滚动区域立即清空旧区域残余惯性，绝不串区漂移。
                self.carry_lines = 0.0;
                self.carry_direction = None;
            } else if gap > STREAM_GAP || stream.direction != direction {
                let cancel_backlog = stream.direction != direction;
                lines += self.finalize_stream_at(now, &mut stream, cancel_backlog);
            } else {
                self.stream = Some(stream);
            }
        }
        if self.stream.is_none() {
            if self.carry_direction != Some(direction) {
                self.carry_lines = 0.0;
                self.carry_direction = Some(direction);
            }
            self.stream = Some(ScrollStream::new(now, target, direction, config));
        }
        let carry = self.carry_lines;
        let stream = self.stream.as_mut().expect("stream initialized");
        stream.push_event(now, direction);
        stream.maybe_promote_kind(now);

        if now.saturating_duration_since(self.last_redraw_at) >= REDRAW_CADENCE
            || stream.just_promoted
        {
            lines += Self::flush_lines_at(&mut self.last_redraw_at, carry, now, stream);
            stream.just_promoted = false;
        }
        lines
    }

    pub(super) fn tick(&mut self) -> Option<(ScrollTarget, i32)> {
        self.tick_at(Instant::now())
    }

    pub(super) fn tick_at(&mut self, now: Instant) -> Option<(ScrollTarget, i32)> {
        let mut stream = self.stream.take()?;
        let target = stream.target;
        let gap = now.saturating_duration_since(stream.last);
        if gap > STREAM_GAP && stream.flushable_now(self.carry_lines) == 0 {
            let lines = self.finalize_stream_at(now, &mut stream, false);
            return (lines != 0).then_some((target, lines));
        }
        let lines = if now.saturating_duration_since(self.last_redraw_at) >= REDRAW_CADENCE {
            Self::flush_lines_at(&mut self.last_redraw_at, self.carry_lines, now, &mut stream)
        } else {
            0
        };
        self.stream = Some(stream);
        (lines != 0).then_some((target, lines))
    }

    pub(super) fn next_deadline(&self, now: Instant) -> Option<Instant> {
        let stream = self.stream.as_ref()?;
        let gap = now.saturating_duration_since(stream.last);
        let flushable = stream.flushable_now(self.carry_lines) != 0;
        let redraw_at = self.last_redraw_at + REDRAW_CADENCE;
        if gap > STREAM_GAP {
            return Some(if flushable { redraw_at.max(now) } else { now });
        }
        let gap_at = stream.last + STREAM_GAP;
        Some(if flushable {
            gap_at.min(redraw_at.max(now))
        } else {
            gap_at
        })
    }

    fn finalize_stream_at(
        &mut self,
        now: Instant,
        stream: &mut ScrollStream,
        cancel_backlog: bool,
    ) -> i32 {
        let carry = self.carry_lines;
        let desired_before = stream.desired_lines_f32(carry);
        stream.finalize_kind();
        stream.limit_finalize_reprice(desired_before, carry);
        let lines = if cancel_backlog {
            0
        } else {
            Self::flush_lines_at(&mut self.last_redraw_at, carry, now, stream)
        };
        if stream.kind != StreamKind::Wheel {
            let remainder = stream.desired_lines_f32(carry) - stream.applied_lines as f32;
            self.carry_lines = remainder.fract();
        } else {
            self.carry_lines = 0.0;
        }
        lines
    }

    fn flush_lines_at(
        last_redraw_at: &mut Instant,
        carry_lines: f32,
        now: Instant,
        stream: &mut ScrollStream,
    ) -> i32 {
        let delta = stream.flushable_now(carry_lines);
        if delta == 0 {
            return 0;
        }
        if stream.coasting() {
            stream.coast_spent += delta.abs();
        }
        stream.applied_lines = stream.applied_lines.saturating_add(delta);
        stream.events_at_flush = stream.event_count;
        *last_redraw_at = now;
        delta
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ghostty_cfg(wheel_rows: usize, viewport: u16) -> ScrollConfig {
        let profile = detect_profile_from("ghostty", "xterm-ghostty", false, false, false);
        assert_eq!(profile.events_per_tick, 3);
        ScrollConfig::from_profile(profile, wheel_rows, viewport)
    }

    fn iterm_cfg(wheel_rows: usize, viewport: u16) -> ScrollConfig {
        let profile = detect_profile_from("iTerm.app", "xterm-256color", false, true, false);
        assert_eq!(profile.events_per_tick, 1);
        ScrollConfig::from_profile(profile, wheel_rows, viewport)
    }

    #[test]
    fn trackpad_fractional_accumulation_moves_smoothly_one_line_at_a_time() {
        let t0 = Instant::now();
        let mut scroll = SmoothScroll::new_at(t0);
        let cfg = ghostty_cfg(2, 40);

        // 每次事件 2/3 行：第 1 个微推蓄力不跳；18ms 后第 2 个微推达到 1.33 → 走 1 行；
        // 第 3 个微推达到 2.0 → 再走 1 行（而非单事件硬跳 2 行）。
        assert_eq!(
            scroll.on_event_at(t0, ScrollTarget::Conversation, ScrollDirection::Up, cfg),
            0
        );
        assert_eq!(
            scroll.on_event_at(
                t0 + Duration::from_millis(18),
                ScrollTarget::Conversation,
                ScrollDirection::Up,
                cfg
            ),
            -1
        );
        assert_eq!(
            scroll.on_event_at(
                t0 + Duration::from_millis(36),
                ScrollTarget::Conversation,
                ScrollDirection::Up,
                cfg
            ),
            -1
        );
        // 80ms 静音结束后清空流并停止定时唤醒（空闲零 CPU）。
        let _ = scroll.tick_at(t0 + Duration::from_millis(130));
        assert!(
            scroll
                .next_deadline(t0 + Duration::from_millis(130))
                .is_none()
        );
    }

    #[test]
    fn fast_trackpad_burst_paces_at_16ms_cadence_and_coasts_down() {
        let t0 = Instant::now();
        let mut scroll = SmoothScroll::new_at(t0);
        let cfg = iterm_cfg(3, 24); // flush_cap = 12

        // 连续 15 个间隔 7ms 的快甩触摸板事件（覆盖多帧，触发 Trackpad 晋升与加速）。
        let mut total_immediate = 0i32;
        for i in 0..15u64 {
            total_immediate += scroll.on_event_at(
                t0 + Duration::from_millis(i * 7),
                ScrollTarget::Conversation,
                ScrollDirection::Down,
                cfg,
            );
        }
        assert!(total_immediate > 0);
        assert!(
            scroll
                .next_deadline(t0 + Duration::from_millis(100))
                .is_some()
        );

        // 手指停下后按 16ms 节拍渐进收尾直至归零。
        let mut coast_ticks = 0;
        let mut t = t0 + Duration::from_millis(105);
        while scroll.next_deadline(t).is_some() && coast_ticks < 20 {
            let _ = scroll.tick_at(t);
            t += Duration::from_millis(16);
            coast_ticks += 1;
        }
        assert!(
            scroll.next_deadline(t).is_none(),
            "stream must finalize cleanly"
        );
    }

    #[test]
    fn direction_reversal_cancels_old_backlog_instantly() {
        let t0 = Instant::now();
        let mut scroll = SmoothScroll::new_at(t0);
        let cfg = ghostty_cfg(3, 30);

        // 先快速向下攒出积压（同帧内多个事件不全部立刻吐出）。
        let _ = scroll.on_event_at(t0, ScrollTarget::Conversation, ScrollDirection::Down, cfg);
        for ms in 1..=10u64 {
            let _ = scroll.on_event_at(
                t0 + Duration::from_millis(ms),
                ScrollTarget::Conversation,
                ScrollDirection::Down,
                cfg,
            );
        }
        // 立刻反向向上：返回值绝不可出现旧方向的顺向残跳（> 0）。
        let reversed = scroll.on_event_at(
            t0 + Duration::from_millis(20),
            ScrollTarget::Conversation,
            ScrollDirection::Up,
            cfg,
        );
        assert!(
            reversed <= 0,
            "reversal must not flush old downward backlog: {reversed}"
        );
    }

    #[test]
    fn multiplexer_profile_normalizes_to_single_event_per_tick() {
        let mux = detect_profile_from("ghostty", "tmux-256color", true, false, false);
        assert_eq!(mux.events_per_tick, 1);
        let vscode = detect_profile_from("vscode", "xterm-256color", false, false, false);
        assert_eq!(vscode.events_per_tick, 1);
        assert!(vscode.vscode_embed);
    }

    #[test]
    fn target_switch_discards_previous_pane_stream() {
        let t0 = Instant::now();
        let mut scroll = SmoothScroll::new_at(t0);
        let cfg = ghostty_cfg(2, 30);

        let _ = scroll.on_event_at(t0, ScrollTarget::Conversation, ScrollDirection::Up, cfg);
        assert!(scroll.next_deadline(t0).is_some());
        // 切到右侧工作区滚动：旧主对话区的残留流与小数应立刻清空，绝不串区。
        let _ = scroll.on_event_at(
            t0 + Duration::from_millis(5),
            ScrollTarget::Workbench,
            ScrollDirection::Down,
            cfg,
        );
        assert_eq!(
            scroll.stream.as_ref().map(|s| s.target),
            Some(ScrollTarget::Workbench)
        );
    }

    #[cfg(feature = "runtime-tests")]
    #[test]
    fn app_smooth_scroll_arms_repaint_deadline_and_cancels_on_page_jump() {
        use crate::tui::UiEvent;
        use crate::tui::snapshot_tests::Harness;
        use crossterm::event::{
            Event, KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind,
        };

        let mut harness = Harness::trusted("smooth-scroll-app", 80, 24);
        for index in 0..40 {
            harness.app.conversation.push_user(format!("row {index}"));
        }
        harness.draw_projection();
        harness.app.test_freeze_tick = false;

        // 连续发送多次滚轮向上事件（模拟触摸板滑动流），应点亮平滑重绘定时器并滚动会话。
        for _ in 0..6 {
            harness.event(UiEvent::Terminal(Event::Mouse(MouseEvent {
                kind: MouseEventKind::ScrollUp,
                column: 10,
                row: 8,
                modifiers: KeyModifiers::NONE,
            })));
        }
        assert!(harness.app.conversation_scroll_from_bottom > 0);
        assert!(
            harness.app.next_repaint_deadline().is_some(),
            "active smooth scroll stream must arm repaint deadline"
        );

        // 按下 PageDown 跳转后应立即清空残余惯性流，避免旧惯性反推画面。
        harness.event(UiEvent::Terminal(Event::Key(KeyEvent::new(
            KeyCode::PageDown,
            KeyModifiers::NONE,
        ))));
        assert!(
            harness
                .app
                .layout
                .smooth_scroll
                .next_deadline(Instant::now())
                .is_none(),
            "PageDown must cancel pending smooth scroll stream"
        );
    }
}
