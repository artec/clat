const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

function loadOutputSpeed() {
  const scope = {
    console,
    performance: { now: () => 0 },
  };
  vm.createContext(scope);
  vm.runInContext(fs.readFileSync('web/output-speed.js', 'utf8'), scope);
  return scope;
}

test('output speed gauge scales strictly to session maximum (100%) across turns', () => {
  const { createOutputSpeedTracker } = loadOutputSpeed();
  const tracker = createOutputSpeedTracker();
  const sid = 'session-1';

  // 空闲无样本：比例为 null。
  let snap = tracker.snapshot(sid);
  assert.equal(snap.gaugeRatio, null);
  assert.equal(snap.displayTps, null);
  assert.equal(snap.peakTps, null);

  // 第 1 次请求：2000ms 生成 200 tokens → 100 tok/s，成为峰值（100%）。
  tracker.onModelRequested(sid, { model: 'demo', now: 1000 });
  tracker.onStreamDelta(sid, { text: 'hello world', now: 1300 });
  tracker.onUsage(sid, { output_tokens: 200, reasoning_tokens: 40 });
  tracker.onModelResponded(sid, { now: 3300, timestampMs: 10000 });

  snap = tracker.snapshot(sid);
  assert.equal(snap.streaming, false);
  assert.equal(snap.displayTps, 100);
  assert.equal(snap.peakTps, 100);
  assert.equal(snap.gaugeRatio, 1);
  assert.equal(snap.estimated, false);
  assert.equal(snap.lastTtftMs, 300);
  assert.equal(snap.totalOutputTokens, 200);
  assert.equal(snap.totalReasoningTokens, 40);

  // 第 2 次请求：2000ms 生成 100 tokens → 50 tok/s，指针应指向本会话峰值的 50%。
  tracker.onModelRequested(sid, { model: 'demo', now: 5000 });
  tracker.onStreamDelta(sid, { text: 'ok', now: 5500 });
  tracker.onUsage(sid, { output_tokens: 100 });
  tracker.onModelResponded(sid, { now: 7500, timestampMs: 20000 });

  snap = tracker.snapshot(sid);
  assert.equal(snap.displayTps, 50);
  assert.equal(snap.peakTps, 100);
  assert.equal(snap.gaugeRatio, 0.5);
  assert.equal(snap.avgTps, 75);
  assert.equal(snap.requestCount, 2);

  // 第 3 次请求：1000ms 生成 160 tokens → 160 tok/s，刷新会话峰值并再次指向 100%。
  tracker.onModelRequested(sid, { model: 'demo', now: 9000 });
  tracker.onStreamDelta(sid, { text: 'fast', now: 9200 });
  tracker.onUsage(sid, { output_tokens: 160 });
  tracker.onModelResponded(sid, { now: 10200, timestampMs: 30000 });

  snap = tracker.snapshot(sid);
  assert.equal(snap.displayTps, 160);
  assert.equal(snap.peakTps, 160);
  assert.equal(snap.gaugeRatio, 1);
  assert.equal(snap.requestCount, 3);
});

test('transient streaming estimate spike calibrates cleanly after authoritative usage arrives', () => {
  const { createOutputSpeedTracker } = loadOutputSpeed();
  const tracker = createOutputSpeedTracker();
  const sid = 'session-cal';

  tracker.onModelRequested(sid, { model: 'demo', now: 1000 });
  tracker.onStreamDelta(sid, { text: 'a'.repeat(400), now: 1100 });
  tracker.onStreamDelta(sid, { text: 'b'.repeat(400), now: 1400 });
  let live = tracker.snapshot(sid);
  assert.equal(live.streaming, true);
  assert.equal(live.estimated, true);
  assert.ok(live.displayTps > 0);
  assert.equal(live.gaugeRatio, 1);

  // 结算后以权威 usage 为准，不被流式瞬时估算永久拉偏峰值。
  tracker.onUsage(sid, { output_tokens: 40 });
  tracker.onModelResponded(sid, { now: 2100, timestampMs: 50000 });
  const settled = tracker.snapshot(sid);
  assert.equal(settled.streaming, false);
  assert.equal(settled.estimated, false);
  assert.equal(settled.displayTps, 40);
  assert.equal(settled.peakTps, 40);
  assert.equal(settled.gaugeRatio, 1);
});

test('sessions isolate stats and fresh session materializes seamlessly without losing active turn', () => {
  const { createOutputSpeedTracker } = loadOutputSpeed();
  const tracker = createOutputSpeedTracker();

  tracker.onModelRequested(null, { model: 'demo', now: 100 });
  tracker.onStreamDelta(null, { text: '你好世界测试内容', now: 200 });
  tracker.materialize('session-real');
  tracker.onRunFinished('session-real', { now: 1200 });

  const realSnap = tracker.snapshot('session-real');
  assert.equal(realSnap.requestCount, 1);
  assert.equal(realSnap.estimated, true);
  assert.ok(realSnap.displayTps > 0);

  // 其他会话完全独立，无串台。
  const otherSnap = tracker.snapshot('session-other');
  assert.equal(otherSnap.requestCount, 0);
  assert.equal(otherSnap.gaugeRatio, null);
});

test('hydrate restores persisted session speed stats after reload without clobbering active stream', () => {
  const { createOutputSpeedTracker } = loadOutputSpeed();
  const tracker = createOutputSpeedTracker();
  const sid = 'session-persisted';

  // 空/缺失的 persisted 字段为安全空操作。
  assert.equal(tracker.hydrate(sid, null), false);
  assert.equal(tracker.hydrate(sid, undefined), false);

  // 冷启动从 conversation.stats.output_speed 回填持久化统计。
  const persisted = {
    request_count: 2,
    latest_tps: 60,
    peak_tps: 120,
    avg_tps: 80,
    last_ttft_ms: 420,
    avg_ttft_ms: 360,
    ttft_count: 2,
    total_output_tokens: 480,
    total_reasoning_tokens: 90,
    total_gen_ms: 6000,
    requests: [
      { index: 1, tps: 120, output_tokens: 240, reasoning_tokens: 60, duration_ms: 2000, ttft_ms: 300, model: 'm1', timestamp_ms: 1000 },
      { index: 2, tps: 60, output_tokens: 240, reasoning_tokens: 30, duration_ms: 4000, ttft_ms: 420, model: 'm1', timestamp_ms: 2000 },
    ],
  };
  assert.equal(tracker.hydrate(sid, persisted), true);
  let snap = tracker.snapshot(sid);
  assert.equal(snap.streaming, false);
  assert.equal(snap.requestCount, 2);
  assert.equal(snap.displayTps, 60);
  assert.equal(snap.peakTps, 120);
  assert.equal(snap.gaugeRatio, 0.5);
  assert.equal(snap.avgTps, 80);
  assert.equal(snap.lastTtftMs, 420);
  assert.equal(snap.avgTtftMs, 360);
  assert.equal(snap.totalOutputTokens, 480);
  assert.equal(snap.totalReasoningTokens, 90);
  assert.equal(snap.estimated, false);

  // 流式进行期间再次 hydrate 不得打断活跃流。
  tracker.onModelRequested(sid, { model: 'm1', now: 1000 });
  tracker.onStreamDelta(sid, { text: 'streaming token', now: 1250 });
  tracker.hydrate(sid, persisted);
  snap = tracker.snapshot(sid);
  assert.equal(snap.streaming, true);

  // 新请求本地刚结算（第 3 次）时，陈旧的 2 次持久化响应不得回滚。
  tracker.onUsage(sid, { output_tokens: 300 });
  tracker.onModelResponded(sid, { now: 2250, timestampMs: 3000 });
  assert.equal(tracker.hydrate(sid, persisted), false);
  snap = tracker.snapshot(sid);
  assert.equal(snap.requestCount, 3);
  assert.equal(snap.peakTps, 300);
});

test('outputSpeedTone classifies throughput bands cleanly for active-run tinting', () => {
  const { outputSpeedTone } = loadOutputSpeed();
  assert.equal(outputSpeedTone(null, false), '');
  assert.equal(outputSpeedTone(null, true), 'steady');
  assert.equal(outputSpeedTone(12, true), 'slow');
  assert.equal(outputSpeedTone(24.9, false), 'slow');
  assert.equal(outputSpeedTone(25, false), 'steady');
  assert.equal(outputSpeedTone(59.9, true), 'steady');
  assert.equal(outputSpeedTone(60, true), 'fast');
  assert.equal(outputSpeedTone(254, true), 'fast');
});
