const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

class FakeNode {
  constructor(tag, css, content) {
    this.tag = tag;
    this.css = css || '';
    this.text = typeof content === 'function' ? content() : content;
    this.children = [];
  }
  append(...children) { this.children.push(...children); }
  replaceChildren() { this.children = []; }
}

function fixture() {
  const state = {
    sessionId: 'old-session', selectionGeneration: 1, connected: true,
    runActive: false, compactionActive: false, switching: false,
    desktopUpdateLocked: false,
    workbench: { session: { id: 'new-session' },
      model: { model: 'k3.1-pro', max_context_tokens: 262144 } },
  };
  let capacity = 262144;
  let calibrated;
  const ring = {
    dataset: {}, style: { setProperty() {} },
    classList: { toggle() {} },
    hasAttribute() { return false; },
    removeAttribute() {},
  };
  const popup = new FakeNode('section');
  const trigger = {
    attrs: new Map(),
    classList: { toggle() {} },
    setAttribute(k, v) { this.attrs.set(k, String(v)); },
    removeAttribute(k) { this.attrs.delete(k); },
    disabled: false,
  };
  const updates = [];
  const scope = {
    state, workbenchShell: { allowance: { update(v) { updates.push(v); } } },
    document: {
      querySelector(selector) {
        if (selector === '.context-ring') return ring;
        if (selector === '.context-usage-popover') return popup;
        return null;
      },
      getElementById(id) { return id === 'context-usage' ? trigger : null; },
    },
    el: (tag, css, value) => new FakeNode(tag, css, value),
    CLATI18n: { locale: 'en-US', attribute() {} },
    experienceText: label => label,
    matchMedia: () => ({matches:true}),
    outputSpeed: { hydrate() {} },
    rpc: async method => {
      assert.equal(method, 'conversation.stats');
      return { context: { used: 12000, capacity, calibrated },
        last_request: { input_tokens: 680765 }, compaction_recommended: false };
    },
  };
  const source = fs.readFileSync('web/conversation-experience.js', 'utf8');
  vm.createContext(scope);
  vm.runInContext(source.slice(source.indexOf('let usageEpoch = 0')), scope);

  function firstRow() {
    const row = popup.children.find(child => child.css === 'usage-row');
    assert.ok(row, 'context is the first row of the popover');
    assert.equal(row.children[0].text, 'context');
    return row.children[1].text;
  }
  return { state, updates, firstRow,
    refreshUsage: () => vm.runInContext('refreshUsage()', scope),
    setCapacity(value) { capacity = value; },
    setCalibrated(value) { calibrated = value; },
    popup,
    trigger,
    contextUsageTone: (p, used = null, threshold = null) =>
      vm.runInContext(`contextUsageTone(${JSON.stringify(p)}, ${JSON.stringify(used)}, ${JSON.stringify(threshold)})`, scope),
  };
}

test('composer context row follows the current Host model when session and model change', async () => {
  const app = fixture();
  // The workbench reply has already switched to a new session; the browser
  // copies state.sessionId immediately afterwards. The stats result belongs
  // to the new session, not the old one.
  const pending = app.refreshUsage();
  app.state.sessionId = 'new-session';
  await pending;
  assert.match(app.firstRow(), /12,000 \/ 262,144/);
  assert.equal(app.updates.at(-1).context.capacity, 262144);

  // Same Kimi model ID, membership changed from Plus to Pro.
  app.state.workbench.model.max_context_tokens = 1048576;
  app.setCapacity(1048576);
  await app.refreshUsage();
  assert.match(app.firstRow(), /12,000 \/ 1,048,576/);

  // Non-binary model windows (Grok or user-specified) are handled exactly.
  app.state.workbench.model = { model: 'grok-4.7', max_context_tokens: 500000 };
  app.setCapacity(500000);
  await app.refreshUsage();
  assert.match(app.firstRow(), /12,000 \/ 500,000/);

  app.state.workbench.model.max_context_tokens = 131072;
  app.setCapacity(131072);
  await app.refreshUsage();
  assert.match(app.firstRow(), /12,000 \/ 131,072/);
});

test('uncalibrated context estimate explains the fallback and keeps actual request usage', async () => {
  const app = fixture();
  app.state.sessionId = 'new-session';
  for (const [calibrated, hint] of [[false, 'estimate_uncalibrated'], [true, 'estimate']]) {
    app.setCalibrated(calibrated);
    await app.refreshUsage();
    assert.equal(app.popup.children.find(child => child.tag === 'small').text, hint);
    assert.ok(app.popup.children.some(child => child.children[0]?.text === 'input'
      && child.children[1]?.text === '680,765'));
  }
});

test('contextUsageTone anchors to dynamic compaction threshold and falls back cleanly', async () => {
  const app = fixture();
  // 1M 窗口（压缩门槛 950K）：80% 门槛（760K）才进入 warning，达到 950K 才转 critical。
  assert.equal(app.contextUsageTone(70, 700_000, 950_000), 'normal');
  assert.equal(app.contextUsageTone(76, 760_000, 950_000), 'warning');
  assert.equal(app.contextUsageTone(94, 940_000, 950_000), 'warning');
  assert.equal(app.contextUsageTone(95, 950_000, 950_000), 'critical');

  // 128K 窗口（压缩门槛 107.8K ≈ 82.2%）：约 65.8% 预警、82.2% 转红。
  assert.equal(app.contextUsageTone(60, 78_600, 107_807), 'normal');
  assert.equal(app.contextUsageTone(66, 86_500, 107_807), 'warning');
  assert.equal(app.contextUsageTone(83, 108_000, 107_807), 'critical');

  // 未提供 compaction_threshold 时的兜底比例与未知容量降级。
  assert.equal(app.contextUsageTone(null), 'normal');
  assert.equal(app.contextUsageTone(74), 'normal');
  assert.equal(app.contextUsageTone(75), 'warning');
  assert.equal(app.contextUsageTone(90), 'critical');

  app.state.sessionId = 'new-session';
  await app.refreshUsage();
  assert.equal(app.trigger.attrs.get('data-tone'), 'normal');
});

test('route cache rate uses cache_rate_input_tokens denominator and clamps to 0..100%', async () => {
  const state = {
    sessionId: 'sess-cache', selectionGeneration: 1, connected: true,
    runActive: false, compactionActive: false, switching: false,
    desktopUpdateLocked: false,
    workbench: { session: { id: 'sess-cache' }, model: { model: 'demo', max_context_tokens: 200000 } },
  };
  const ring = {
    dataset: {}, style: { setProperty() {} },
    classList: { toggle() {} },
    hasAttribute() { return false; },
    removeAttribute() {},
  };
  const popup = new FakeNode('section');
  const trigger = {
    attrs: new Map(), classList: { toggle() {} },
    setAttribute(k, v) { this.attrs.set(k, String(v)); },
    removeAttribute(k) { this.attrs.delete(k); },
    disabled: false,
  };
  const scope = {
    state, workbenchShell: { allowance: { update() {} } },
    document: {
      querySelector(selector) {
        if (selector === '.context-ring') return ring;
        if (selector === '.context-usage-popover') return popup;
        return null;
      },
      getElementById(id) { return id === 'context-usage' ? trigger : null; },
    },
    el: (tag, css, value) => new FakeNode(tag, css, value),
    CLATI18n: { locale: 'en-US', attribute() {} },
    experienceText: label => label,
    matchMedia: () => ({ matches: true }),
    outputSpeed: { hydrate() {} },
    rpc: async () => ({
      context: { used: 20000, capacity: 200000, compaction_threshold: 172600, calibrated: true },
      last_request: { input_tokens: 20000, output_tokens: 400, cached_input_tokens: 18000 },
      // 累计 input 含一笔未上报缓存的 20,000 请求；纯上报分母为 20,000，命中率应为 90.0% 而非 45.0%。
      route: { input_tokens: 40000, output_tokens: 800, cached_input_tokens: 18000, cache_rate_input_tokens: 20000 },
      compaction_recommended: false,
    }),
  };
  const source = fs.readFileSync('web/conversation-experience.js', 'utf8');
  vm.createContext(scope);
  vm.runInContext(source.slice(source.indexOf('let usageEpoch = 0')), scope);
  await vm.runInContext('refreshUsage()', scope);

  const cacheRows = popup.children
    .filter(child => child.css === 'usage-row' && child.children[0]?.text === 'cache_rate')
    .map(child => child.children[1].text);
  assert.deepEqual(cacheRows, ['90.0%', '90.0%']);
});
