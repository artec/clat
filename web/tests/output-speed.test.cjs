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
