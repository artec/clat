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
    this.dataset = {};
    this.style = {};
  }
  get all() { return this.children.flatMap(child => [child, ...child.all]); }
  querySelectorAll(selector) {
    assert.equal(selector, 'details[open]');
    return this.all.filter(node => node.tag === 'details' && node.open);
  }
  setAttribute() {}
  append(...children) { this.children.push(...children); }
  replaceChildren() { this.children = []; }
}

function fixture(stats = {}) {
  const state = {
    sessionId: 'old-session', selectionGeneration: 1, connected: true,
    runActive: false, compactionActive: false, switching: false,
    desktopUpdateLocked: false,
    workbench: { session: { id: 'new-session' },
      model: { model: 'k3.1-pro', max_context_tokens: 262144 } },
  };
  let capacity = 262144;
  let compactionCount, recommended = false, compactions = 0;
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
    experienceText: (label, args) => label === 'usage_compactions' ? args.count : label,
    matchMedia: () => ({matches:true}),
    outputSpeed: { hydrate() {} },
    activeComposerPopup: null,
    compactCurrentSession: async () => { compactions++; },
    rpc: async method => {
      assert.equal(method, 'conversation.stats');
      return { context: { used: 12000, capacity }, compaction_count: compactionCount,
        last_request: { input_tokens: 680765 }, compaction_recommended: recommended, ...stats };
    },
  };
  const source = fs.readFileSync('web/conversation-experience.js', 'utf8');
  vm.createContext(scope);
  vm.runInContext(source.slice(source.indexOf('let usageEpoch = 0')), scope);

  function firstRow() {
    const row = popup.children.find(child => child.css === 'usage-total');
    assert.ok(row, 'context is the first row of the popover');
    assert.equal(row.children[0].text, 'usage_percent');
    return row.children[1].text;
  }
  return { state, updates, firstRow, parts: scope.contextUsageParts, cache: scope.requestCacheParts,
    refreshUsage: () => vm.runInContext('refreshUsage()', scope),
    setCapacity(value) { capacity = value; },
    setCompactionCount(value) { compactionCount = value; },
    setRecommended(value) { recommended = value; },
    get compactions() { return compactions; },
    popup,
    trigger,
    contextUsageTone: (p, used = null, threshold = null) =>
      vm.runInContext(`contextUsageTone(${JSON.stringify(p)}, ${JSON.stringify(used)}, ${JSON.stringify(threshold)})`, scope),
  };
}

test('usage details keep only cumulative counts while the rail alone receives the balance', async () => {
  const allowance = { status: 'available', items: [{ kind: 'money', value: '42.75', unit: 'USD' }] };
  const app = fixture({ allowance, route: { input_tokens: 900000 } });
  app.state.sessionId = app.state.workbench.session.id;
  await app.refreshUsage();
  assert.equal(app.updates.at(-1).allowance, allowance);
  const details = app.popup.all.find(node => node.dataset.part === 'totals');
  assert.ok(details.all.some(node => node.text === '900,000'));
  assert.ok(!details.all.some(node => node.text === '680,765'));
  assert.ok(!details.all.some(node => String(node.text).includes('42.75')));

  const empty = fixture({ allowance, last_request: { input_tokens: 500, cached_input_tokens: 200 } });
  empty.state.sessionId = empty.state.workbench.session.id;
  await empty.refreshUsage();
  assert.equal(empty.updates.at(-1).allowance, allowance);
  assert.ok(empty.popup.all.some(node => node.css === 'usage-cache'));
  assert.ok(!empty.popup.all.some(node => node.dataset.part === 'totals'));
});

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

test('badge tracks session compactions independently of cumulative usage', async () => {
  const app = fixture({ session: { input_tokens: 680765 } });
  app.state.sessionId = 'new-session';
  for (const count of [undefined, 0, 1, 2, 2, 0]) {
    app.setCompactionCount(count);
    await app.refreshUsage();
    assert.equal(app.popup.all.find(child => child.css === 'usage-badge')?.text, count || undefined);
    assert.ok(app.popup.all.some(child => child.children[0]?.text === 'input'
      && child.children[1]?.text === '680,765'));
  }
});

test('manual compaction follows the Host recommendation and only runs on demand', async () => {
  const app = fixture();
  app.state.sessionId = 'new-session';
  const button = () => app.popup.all.find(child => child.css.includes('usage-compact') && child.tag === 'button');
  await app.refreshUsage();
  assert.equal(button(), undefined);
  app.setRecommended(true);
  app.state.runActive = true;
  await app.refreshUsage();
  assert.equal(button().disabled, true);
  app.state.runActive = false;
  await app.refreshUsage();
  assert.equal(button().disabled, false);
  assert.equal(app.compactions, 0);
  await button().onclick();
  assert.equal(app.compactions, 1);
  app.setRecommended(false);
  await app.refreshUsage();
  assert.equal(button(), undefined);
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
      last_request: { input_tokens: 10000, output_tokens: 400, cached_input_tokens: 8000 },
      // 累计 input 含一笔未上报缓存的 20,000 请求；纯上报分母为 20,000，命中率应为 90.0% 而非 45.0%。
      route: { input_tokens: 40000, output_tokens: 800, cached_input_tokens: 18000, cache_rate_input_tokens: 20000 },
      compaction_recommended: false,
    }),
  };
  const source = fs.readFileSync('web/conversation-experience.js', 'utf8');
  vm.createContext(scope);
  vm.runInContext(source.slice(source.indexOf('let usageEpoch = 0')), scope);
  await vm.runInContext('refreshUsage()', scope);

  const cacheRows = popup.all
    .filter(child => child.css === 'usage-row' && child.children[0]?.text === 'cache_rate')
    .map(child => child.children[1].text);
  assert.deepEqual(cacheRows, ['90.0%']);
  const cache = popup.all.find(node => node.css === 'usage-cache');
  assert.deepEqual(cache.all.filter(node => node.css === 'usage-share').map(node => node.text),
    ['80.0%', '20.0%']);
});

test('refreshUsage ignores stale workbench generation on reconnect and popover open retries after failure', async () => {
  const state = {
    sessionId: 'reconnected-session',
    selectionGeneration: 2,
    connected: true,
    runActive: false,
    compactionActive: false,
    switching: false,
    desktopUpdateLocked: false,
    // 模拟重启/重连后 workbench 快照仍滞留在上一代数（generation=1, old-session）。
    workbench: {
      selection_generation: 1,
      session: { id: 'old-session' },
      model: { model: 'old-model', max_context_tokens: 128000 },
    },
  };
  let calls = 0;
  let shouldFail = false;
  let openPopover = null;
  let now = 10_000;
  const ring = {
    dataset: {}, style: { setProperty() {} },
    classList: { toggle() {} },
    hasAttribute() { return false; },
    removeAttribute() {},
    append() {},
  };
  const popup = new FakeNode('section');
  popup.setAttribute = () => {};
  const trigger = {
    attrs: new Map(), classList: { toggle() {} },
    setAttribute(k, v) { this.attrs.set(k, String(v)); },
    removeAttribute(k) { this.attrs.delete(k); },
    append() {},
    disabled: false,
  };
  const scope = {
    state,
    Date: { now: () => now },
    workbenchShell: { allowance: { update() {} } },
    document: {
      createElementNS() {
        return {
          setAttribute() {},
          append() {},
          style: {},
        };
      },
      querySelector(selector) {
        if (selector === '.context-ring') return ring;
        if (selector === '.context-usage-popover') return popup;
        return null;
      },
      getElementById(id) { return id === 'context-usage' ? trigger : null; },
    },
    el: (tag, css, value) => {
      if (css === 'context-ring') return ring;
      if (css.includes('context-usage-popover')) return popup;
      if (css.includes('usage-trigger')) return trigger;
      return new FakeNode(tag, css, value);
    },
    CLATI18n: { locale: 'en-US', attribute() {}, onChange() {} },
    experienceText: label => label,
    matchMedia: () => ({ matches: true }),
    outputSpeed: { hydrate() {} },
    attachComposerPopup(_seat, _trigger, _popup, onOpen) {
      openPopover = onOpen;
      return { toggle() {} };
    },
    rpc: async () => {
      calls += 1;
      if (shouldFail) throw new Error('host restarting');
      return {
        context: { used: 8000, capacity: 200000, compaction_threshold: 172600, calibrated: true },
        last_request: { input_tokens: 8000, output_tokens: 200, cached_input_tokens: 6000, model: 'model-a' },
        route: null,
        session: { input_tokens: 16000, output_tokens: 400, cached_input_tokens: 6000, cache_rate_input_tokens: 8000 },
        compaction_recommended: false,
      };
    },
  };
  const source = fs.readFileSync('web/conversation-experience.js', 'utf8');
  vm.createContext(scope);
  vm.runInContext(source.slice(source.indexOf('let usageEpoch = 0')), scope);
  const actions = { prepend() {} };
  vm.runInContext('installUsagePopover', scope)(actions);

  // 1. 即使 workbench 仍停留在旧 generation，refreshUsage 也以权威 state.sessionId 落地响应。
  await vm.runInContext('refreshUsage()', scope);
  assert.equal(calls, 1);
  assert.match(popup.children.find(c => c.css === 'usage-total').children[1].text, /8,000 \/ 200,000/);

  // 2. 新模型还没有路由累计，明细展示会话累计，缓存区保留上次请求的来源模型。
  state.workbench = {
    selection_generation: 2,
    session: { id: 'reconnected-session' },
    model: { model: 'model-b', max_context_tokens: 200000 },
  };
  await vm.runInContext('refreshUsage()', scope);
  const headings = popup.all.filter(c => c.tag === 'h3').map(c => c.text);
  assert.deepEqual(headings, ['session']);
  const cache = popup.all.find(node => node.css === 'usage-cache');
  assert.ok(cache.all.some(node => node.text === 'model-a'));
  const totals = () => popup.all.find(node => node.dataset.part === 'totals').all
    .filter(node => node.css === 'usage-row').map(node => node.children[1].text);
  assert.deepEqual(totals(), ['16,000', '400', '6,000', '75.0%']);

  // 3. 当当前路由已有统计且与全会话累计不同时，只展示 route 不再叠第二份 session 表，防止撑高出滚动条。
  const origRpc = scope.rpc;
  scope.rpc = async () => ({
    context: { used: 8000, capacity: 200000, compaction_threshold: 172600, calibrated: true },
    last_request: { input_tokens: 8000, output_tokens: 200, cached_input_tokens: 6000, model: 'model-b' },
    route: { input_tokens: 12000, output_tokens: 300, cached_input_tokens: 6000, cache_rate_input_tokens: 8000 },
    session: { input_tokens: 20000, output_tokens: 500, cached_input_tokens: 10000, cache_rate_input_tokens: 16000 },
    compaction_recommended: false,
  });
  await vm.runInContext('refreshUsage()', scope);
  assert.deepEqual(
    popup.all.filter(c => c.tag === 'h3').map(c => c.text),
    ['route']
  );
  assert.deepEqual(totals(), ['12,000', '300', '6,000', '75.0%']);
  scope.rpc = origRpc;

  // 4. 若一次拉取因重启瞬断失败，超过节流窗口后悬停打开弹框必须自动触发补拉并恢复数据。
  shouldFail = true;
  await vm.runInContext('refreshUsage()', scope);
  assert.equal(popup.children.find(c => c.css === 'usage-total').children[1].text, 'unavailable');
  shouldFail = false;
  now += 2_000;
  openPopover();
  await new Promise(resolve => setImmediate(resolve));
  assert.match(popup.children.find(c => c.css === 'usage-total').children[1].text, /8,000 \/ 200,000/);
});

test('context parts account for the input once and never invent capacity or negative space', () => {
  const app = fixture();
  const breakdown = {history: 700, image_tokens: 300, base_prompt: 100, plan_policy: 20,
    goal_policy: 10, task_policy: 5, tool_schemas: 40, project_instructions: 30,
    skill_catalog: 25, invoked_skill: 20, runtime_context: 40};
  const context = {used: 1000, capacity: 2000, output_reserve: 500, breakdown};
  const parts = app.parts(context);
  const counts = entries => Object.fromEntries(entries.map(({key, count}) => [key, count]));
  assert.deepEqual(counts(parts), {messages:700, system:135, tool_schemas:40,
    project_instructions:30, skills:45, runtime_context:40, other:10, remaining:1000});
  assert.deepEqual(counts(parts[0].children), {messages_text:400, image_tokens:300});
  assert.deepEqual(counts(app.parts({...context, used: 600})), {used:600, remaining:1400});
  assert.deepEqual(counts(app.parts({used: 1100, capacity: 1000})), {used:1100, remaining:0});
  assert.deepEqual(counts(app.parts({used: 1100, capacity: null})), {used:1100});
});

test('request cache shares use the latest reported input and distinguish zero from absent', () => {
  const app = fixture();
  const counts = cached => Array.from(app.cache({input_tokens:100, cached_input_tokens:cached}), part => part.count);
  assert.deepEqual(counts(65), [65,35]);
  assert.deepEqual(counts(0), [0,100]);
  assert.deepEqual(counts(100), [100,0]);
  for (const invalid of [null, undefined, -1, 110]) assert.deepEqual(counts(invalid), []);
  assert.equal(app.cache({input_tokens:0,cached_input_tokens:0}).length, 0);
});
