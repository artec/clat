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

test('speed gauge uses symmetric 240-degree open-bottom arc with 0% on left (-120deg) and 100% on right (+120deg)', () => {
  const scope = {
    console,
    performance: { now: () => 0 },
    document: {
      createElementNS(_ns, tag) {
        const attrs = new Map();
        return {
          tag,
          attrs,
          children: [],
          setAttribute(k, v) { attrs.set(k, String(v)); },
          getAttribute(k) { return attrs.get(k); },
          append(...nodes) { this.children.push(...nodes); },
        };
      },
    },
  };
  vm.createContext(scope);
  vm.runInContext(fs.readFileSync('web/output-speed.js', 'utf8'), scope);
  const { speedGaugeAngle, createSpeedGaugeSvg } = scope;

  // 0%（含空闲态）指向左下 -120°，50% 指向正顶 0°，100% 指向右下 +120°，左右严格镜像对称。
  assert.equal(speedGaugeAngle(null), -120);
  assert.equal(speedGaugeAngle(0), -120);
  assert.equal(speedGaugeAngle(0.5), 0);
  assert.equal(speedGaugeAngle(1), 120);
  assert.equal(speedGaugeAngle(-0.5), -120);
  assert.equal(speedGaugeAngle(1.5), 120);

  // 底轨与亮弧共用同一条底部开口 240° 路径，且圆心、指针转轴与中心轮毂严格同心 (9, 10.5)。
  const { track, fill, needle, hub } = createSpeedGaugeSvg();
  assert.equal(track.tag, 'path', 'track must be an open-bottom arc path, not a closed 360deg circle');
  assert.equal(track.getAttribute('d'), fill.getAttribute('d'));
  assert.equal(needle.getAttribute('x1'), '9');
  assert.equal(needle.getAttribute('y1'), '10.5');
  assert.equal(hub.getAttribute('cx'), '9');
  assert.equal(hub.getAttribute('cy'), '10.5');

  const d = track.getAttribute('d');
  const match = d.match(/^M\s+([\d.]+)\s+([\d.]+)\s+A\s+([\d.]+)\s+([\d.]+)\s+0\s+1\s+1\s+([\d.]+)\s+([\d.]+)$/);
  assert.ok(match, `unexpected arc path: ${d}`);
  const [, x1, y1, rx, ry, x2, y2] = match.map(Number);
  assert.equal(rx, ry);
  assert.ok(x1 < 9 && x2 > 9, '0% endpoint must be on left and 100% endpoint on right');
  assert.ok(Math.abs((9 - x1) - (x2 - 9)) < 0.01, 'left and right endpoints must be mirror symmetric');
  assert.equal(y1, y2, 'left and right endpoints must share exact vertical baseline');
});

test('trend hover selects the first and last sample at the chart edges', () => {
  const scope = loadOutputSpeed();
  const node = tag => ({
    tag, children: [], attrs: {},
    append(...items) { this.children.push(...items); },
    appendChild(item) { this.append(item); },
    setAttribute(key, value) { this.attrs[key] = value; },
    addEventListener(event, callback) { this[event] = callback; },
  });
  scope.el = node;
  scope.CLATI18n = { attribute() {} };
  scope.experienceText = (_, args) => args.index;
  scope.document = {createElementNS: (_, tag) => node(tag)};
  const card = scope.renderSpeedSparkline([{index:1,tps:10}, {index:2,tps:90}], 50);
  const svg = card.children.find(child => child.tag === 'svg');
  const width = Number(svg.attrs.viewBox.split(' ')[2]);
  svg.getBoundingClientRect = () => ({left:25, width:320});
  for (const [clientX, expected] of [[25, 0], [345, width]]) {
    svg.pointermove({clientX});
    const cursor = svg.children.find(child => child.tag === 'line' && child.attrs.x1 === child.attrs.x2);
    assert.equal(Number(cursor.attrs.x1), expected);
  }
});
