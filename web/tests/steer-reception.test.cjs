const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

function makeNode(tag, className = '', text = '') {
  const listeners = new Map();
  const node = {
    tag,
    className,
    textContent: typeof text === 'function' ? String(text()) : String(text || ''),
    hidden: false,
    disabled: false,
    dataset: {},
    attributes: {},
    children: [],
    parent: null,
    get parentNode() { return node.parent; },
    get isConnected() { return this.parent !== null; },
    classList: {
      add(...names) {
        const set = new Set(node.className.split(/\s+/).filter(Boolean));
        for (const name of names) set.add(name);
        node.className = [...set].join(' ');
      },
      remove(...names) {
        const drop = new Set(names);
        node.className = node.className.split(/\s+/).filter(part => part && !drop.has(part)).join(' ');
      },
      toggle(name, force) {
        const has = node.classList.contains(name);
        const on = force === undefined ? !has : Boolean(force);
        if (on) node.classList.add(name); else node.classList.remove(name);
        return on;
      },
      contains(name) { return node.className.split(/\s+/).includes(name); },
    },
    setAttribute(name, value) { node.attributes[name] = String(value); },
    getAttribute(name) { return node.attributes[name]; },
    append(...kids) {
      for (const kid of kids) {
        if (!kid) continue;
        if (kid.parent) kid.remove();
        kid.parent = node;
        node.children.push(kid);
      }
    },
    replaceChildren(...kids) {
      for (const child of node.children) child.parent = null;
      node.children = [];
      node.append(...kids);
    },
    before(kid) {
      if (!node.parent) return;
      if (kid.parent) kid.remove();
      const idx = node.parent.children.indexOf(node);
      kid.parent = node.parent;
      node.parent.children.splice(idx, 0, kid);
    },
    after(kid) {
      if (!node.parent) return;
      if (kid.parent) kid.remove();
      const idx = node.parent.children.indexOf(node);
      kid.parent = node.parent;
      node.parent.children.splice(idx + 1, 0, kid);
    },
    remove() {
      if (!node.parent) return;
      const idx = node.parent.children.indexOf(node);
      if (idx !== -1) node.parent.children.splice(idx, 1);
      node.parent = null;
    },
    addEventListener(type, fn) {
      if (!listeners.has(type)) listeners.set(type, []);
      listeners.get(type).push(fn);
    },
    click() {
      if (node.disabled) return;
      for (const fn of listeners.get('click') || []) fn({ currentTarget: node });
    },
    querySelectorAll(classToken) {
      const want = classToken.startsWith('.') ? classToken.slice(1) : classToken;
      const out = [];
      const walk = cur => {
        if (cur.classList.contains(want)) out.push(cur);
        for (const child of cur.children) walk(child);
      };
      for (const child of node.children) walk(child);
      return out;
    },
  };
  return node;
}

function createHarness(options = {}) {
  const transcript = makeNode('div', 'transcript');
  transcript.parent = { children: [transcript] };
  const rpcCalls = [];
  const inputActions = [];
  const pendingInputStore = { items: [], paused: false, interrupting: false };
  const scope = {
    Map,
    Set,
    Array,
    Promise,
    workspacePrefix: 'ws',
    state: {
      sessionId: 'sess-1',
      runActive: true,
      turnTarget: 'rpc-1:1',
      selectionGeneration: 3,
      draft: { images: [], scope: null, clientMessageId: 'draft-1' },
      workbench: { methods: ['input.submit', 'input.delete', 'input.interrupt'] },
    },
    dom: { transcript, prompt: { value: '' } },
    liveMessageNodes: [],
    pendingInputStore,
    inputOperations: new Set(),
    userMessageReader: { update() {} },
    CLATI18n: {
      locale: 'zh-Hans',
      msg: key => key,
      bind(node, prop, fn) { node[prop] = String(fn()); },
    },
    el: makeNode,
    addUserMessage(text) {
      const node = makeNode('article', 'msg user', text);
      const anchor = options.runActivity?.anchor?.();
      if (anchor && anchor.parentNode === transcript) anchor.before(node);
      else transcript.append(node);
      return node;
    },
    scrollIfFollowing() {},
    newOpaqueClientId: prefix => `${prefix}-auto-1`,
    inputText: key => `input.${key}`,
    showAcceptedInputFeedback() {},
    updateRunState() {},
    async refreshPendingInputs() {},
    async rpc(method, params) {
      rpcCalls.push({ method, params });
      return { ok: true };
    },
    async performInputAction(action, item) {
      inputActions.push({ action, item });
    },
    ...(options.runActivity ? { runActivity: options.runActivity } : {}),
  };
  vm.runInNewContext(fs.readFileSync('web/composer-ux.js', 'utf8'), scope);
  return { scope, transcript, rpcCalls, inputActions, pendingInputStore };
}

test('handled steer reception preserves user bubble, detaches from liveMessageNodes, and supports skipReception forward', async () => {
  const { scope, transcript, rpcCalls } = createHarness();
  scope.echoOptimisticSteering('in-1', '做到哪一步了？');
  assert.equal(scope.liveMessageNodes.length, 1);

  scope.handleSteerReceptionEvent({
    session_id: 'sess-1',
    input_id: 'in-1',
    input_text: '做到哪一步了？',
    phase: 'started',
    verdict: 'pending',
    delta: '',
    text: '',
    withdrawn: false,
  });
  scope.handleSteerReceptionEvent({
    session_id: 'sess-1',
    input_id: 'in-1',
    input_text: '做到哪一步了？',
    phase: 'delta',
    verdict: 'handled',
    delta: '主模型正在检查测试，',
    text: '',
    withdrawn: false,
  });
  scope.handleSteerReceptionEvent({
    session_id: 'sess-1',
    input_id: 'in-1',
    input_text: '做到哪一步了？',
    phase: 'completed',
    verdict: 'handled',
    delta: '',
    text: '主模型正在检查测试，尚未修改代码。',
    withdrawn: true,
  });

  // 撤回后从 liveMessageNodes 剥离，避免 reconcile 删除用户提问气泡或污染 durable seq。
  assert.equal(scope.liveMessageNodes.length, 0);
  scope.reconcileOptimisticSteering([]);
  assert.equal(transcript.children.length, 2);
  assert.equal(transcript.children[0].classList.contains('is-reception-handled'), true);
  assert.equal(transcript.children[0].classList.contains('provisional'), false);

  const card = transcript.children[1];
  assert.equal(card.classList.contains('is-handled'), true);
  assert.equal(card.querySelectorAll('.steer-reception-body')[0].textContent, '主模型正在检查测试，尚未修改代码。');

  // 点击“仍转交主模型”必须携带 skipReception: true 防止二次分流循环。
  const buttons = card.querySelectorAll('.steer-reception-action');
  assert.equal(buttons.length, 1);
  assert.equal(buttons[0].dataset.action, 'forward');
  buttons[0].click();
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(rpcCalls.length, 1);
  assert.equal(rpcCalls[0].method, 'input.submit');
  assert.equal(rpcCalls[0].params.placement, 'next-step');
  assert.equal(rpcCalls[0].params.skipReception, true);
  assert.equal(rpcCalls[0].params.text, '做到哪一步了？');
});

test('pass reception renders withdraw/interrupt controls, hides them on settlement, and clears on reset', () => {
  const { scope, transcript, inputActions, pendingInputStore } = createHarness();
  pendingInputStore.items.push({ id: 'in-2', version: 2, phase: 'queued', text: '把输出改成 JSON' });

  // 模拟 SSE 先于 RPC 乐观回显到达的竞态：先建卡、再回显，用户气泡仍必须排在接待卡之前。
  scope.handleSteerReceptionEvent({
    session_id: 'sess-1',
    input_id: 'in-2',
    input_text: '把输出改成 JSON',
    phase: 'started',
    verdict: 'pending',
    delta: '',
    text: '',
    withdrawn: false,
  });
  scope.echoOptimisticSteering('in-2', '把输出改成 JSON');
  assert.equal(transcript.children.length, 2);
  assert.equal(transcript.children[0].classList.contains('user'), true);
  assert.equal(transcript.children[1].classList.contains('steer-reception-card'), true);

  scope.handleSteerReceptionEvent({
    session_id: 'sess-1',
    input_id: 'in-2',
    input_text: '把输出改成 JSON',
    phase: 'completed',
    verdict: 'pass',
    delta: '',
    text: '收到，已转交主模型在下一步改为 JSON 输出。',
    withdrawn: false,
  });

  const card = transcript.children[1];
  const buttons = card.querySelectorAll('.steer-reception-action');
  assert.deepEqual(buttons.map(b => b.dataset.action), ['withdraw', 'interrupt']);
  buttons[1].click();
  assert.equal(inputActions.length, 1);
  assert.equal(inputActions[0].action, 'interrupt');
  assert.equal(inputActions[0].item.id, 'in-2');

  // 主模型 claim 后（settleOptimisticSteering），卡片进入 settled 态、隐藏操作按钮，且用户气泡必须仍在接待卡上方。
  assert.equal(scope.settleOptimisticSteering('in-2'), true);
  assert.equal(card.classList.contains('is-settled'), true);
  assert.equal(card.querySelectorAll('.steer-reception-action').length, 0);
  assert.equal(transcript.children[0].classList.contains('user'), true, 'settled user bubble must stay above its reception card');
  assert.equal(transcript.children[1], card, 'reception card must stay below its own user bubble');

  // 重建转录（replay/切换会话）必须清空全部临时接待卡。
  scope.resetOptimisticSteering();
  assert.equal(transcript.querySelectorAll('.steer-reception-card').length, 0);
});

test('interrupt reception marks card interrupting, survives old run finish, and settles on handoff run start', () => {
  const { scope, transcript, pendingInputStore } = createHarness();
  pendingInputStore.items.push({ id: 'in-3', version: 1, phase: 'queued', text: '停一下，改用方案 B' });
  scope.echoOptimisticSteering('in-3', '停一下，改用方案 B');

  scope.handleSteerReceptionEvent({
    session_id: 'sess-1',
    input_id: 'in-3',
    input_text: '停一下，改用方案 B',
    phase: 'delta',
    verdict: 'interrupt',
    delta: '收到，立刻停下当前步骤并切换到方案 B。',
    text: '',
    withdrawn: false,
    interrupted: true,
  });

  const card = transcript.children[1];
  assert.equal(card.classList.contains('is-interrupt'), true);
  assert.equal(card.querySelectorAll('.steer-reception-action').length, 0);
  assert.equal(card.querySelectorAll('.steer-reception-status')[0].textContent, 'reception.status_interrupt');

  // 旧 run 被打断结束（finishOptimisticSteering）时，自动切换确认卡必须保留不被抹掉。
  scope.finishOptimisticSteering();
  assert.equal(card.isConnected, true);

  // 新 handoff run 启动（resetOptimisticSteering(clientMessageId)）后，卡片平滑转为 settled。
  scope.resetOptimisticSteering('in-3');
  assert.equal(card.isConnected, true);
  assert.equal(card.classList.contains('is-settled'), true);
  assert.equal(card.querySelectorAll('.steer-reception-status')[0].textContent, 'reception.status_settled');
});

test('settling out-of-order steering and non-echoed claims keep user bubble before reception card and ahead of runActivity', () => {
  const activityNode = makeNode('div', 'run-activity');
  const { scope, transcript } = createHarness({
    runActivity: { anchor: () => activityNode.isConnected ? activityNode : null },
  });
  transcript.append(activityNode);

  const label = () => transcript.children.map(node => (
    node.classList.contains('run-activity')
      ? 'activity'
      : node.classList.contains('steer-reception-card')
        ? `card:${node.dataset.inputId}`
        : `user:${node.textContent}`
  ));

  // 1. 两条插话先后回显并建卡，均排在 runActivity 之前且用户气泡各自在其接待卡上方。
  scope.echoOptimisticSteering('a', 'A');
  scope.handleSteerReceptionEvent({ session_id: 'sess-1', input_id: 'a', input_text: 'A', phase: 'completed', verdict: 'pass', text: '收到 A', withdrawn: false });
  scope.echoOptimisticSteering('b', 'B');
  scope.handleSteerReceptionEvent({ session_id: 'sess-1', input_id: 'b', input_text: 'B', phase: 'completed', verdict: 'pass', text: '收到 B', withdrawn: false });
  assert.deepEqual(label(), ['user:A', 'card:a', 'user:B', 'card:b', 'activity']);

  // 2. 宿主先结算 B、再结算 A：整体按回执顺序移动 [user, card] 对，绝不拆散或掉到 runActivity 后面。
  assert.equal(scope.settleOptimisticSteering('b'), true);
  assert.deepEqual(label(), ['user:A', 'card:a', 'user:B', 'card:b', 'activity']);
  assert.equal(scope.settleOptimisticSteering('a'), true);
  assert.deepEqual(label(), ['user:B', 'card:b', 'user:A', 'card:a', 'activity']);

  // 3. 未命中乐观回显（如他端发送）时，接待卡先到，正式用户气泡后到，仍须摆在接待卡上方。
  scope.handleSteerReceptionEvent({ session_id: 'sess-1', input_id: 'c', input_text: 'C', phase: 'completed', verdict: 'pass', text: '收到 C', withdrawn: false });
  assert.deepEqual(label(), ['user:B', 'card:b', 'user:A', 'card:a', 'card:c', 'activity']);
  assert.equal(scope.settleOptimisticSteering('c'), false);
  const userC = scope.addUserMessage('C');
  scope.alignSteerReceptionAfterUser('c', userC);
  assert.deepEqual(label(), ['user:B', 'card:b', 'user:A', 'card:a', 'user:C', 'card:c', 'activity']);

  // 4. 仅剩一对且已贴在 runActivity 前面时，重复结算判断不会错误重插或拆离。
  const origBefore = activityNode.before.bind(activityNode);
  let moved = false;
  activityNode.before = node => { moved = true; return origBefore(node); };
  scope.echoOptimisticSteering('d', 'D');
  scope.handleSteerReceptionEvent({ session_id: 'sess-1', input_id: 'd', input_text: 'D', phase: 'completed', verdict: 'pass', text: '收到 D', withdrawn: false });
  moved = false;
  assert.equal(scope.settleOptimisticSteering('d'), true);
  assert.equal(moved, false, 'already-ordered trailing pair must not be detached and re-inserted');
  assert.deepEqual(label(), ['user:B', 'card:b', 'user:A', 'card:a', 'user:C', 'card:c', 'user:D', 'card:d', 'activity']);
});

test('stale instance_id events cannot overwrite or remove a newer reception instance', () => {
  const { scope, transcript } = createHarness();
  scope.echoOptimisticSteering('dup-1', '进度如何？');

  // 旧实例（instance_id = 1）先输出部分内容。
  scope.handleSteerReceptionEvent({
    session_id: 'sess-1',
    input_id: 'dup-1',
    instance_id: 1,
    input_text: '进度如何？',
    phase: 'delta',
    verdict: 'pass',
    delta: '旧流内容',
    text: '',
    withdrawn: false,
  });

  // 新实例（instance_id = 2）启动并开始输出，必须重置旧实例残留文本。
  scope.handleSteerReceptionEvent({
    session_id: 'sess-1',
    input_id: 'dup-1',
    instance_id: 2,
    input_text: '进度如何？',
    phase: 'started',
    verdict: 'pending',
    delta: '',
    text: '',
    withdrawn: false,
  });
  scope.handleSteerReceptionEvent({
    session_id: 'sess-1',
    input_id: 'dup-1',
    instance_id: 2,
    input_text: '进度如何？',
    phase: 'delta',
    verdict: 'pass',
    delta: '新流内容',
    text: '',
    withdrawn: false,
  });

  // 随后迟到的旧实例（instance_id = 1）发来 completed/cancelled/failed，一律必须忽略。
  scope.handleSteerReceptionEvent({
    session_id: 'sess-1',
    input_id: 'dup-1',
    instance_id: 1,
    input_text: '进度如何？',
    phase: 'completed',
    verdict: 'pass',
    delta: '',
    text: '过期完成覆盖',
    withdrawn: false,
  });
  scope.handleSteerReceptionEvent({
    session_id: 'sess-1',
    input_id: 'dup-1',
    instance_id: 1,
    input_text: '进度如何？',
    phase: 'cancelled',
    verdict: 'pass',
    delta: '',
    text: '',
    withdrawn: false,
  });
  scope.handleSteerReceptionEvent({
    session_id: 'sess-1',
    input_id: 'dup-1',
    instance_id: 1,
    input_text: '进度如何？',
    phase: 'failed',
    verdict: 'pass',
    delta: '',
    text: '',
    withdrawn: false,
  });

  const cards = transcript.querySelectorAll('.steer-reception-card');
  assert.equal(cards.length, 1, 'stale cancelled/failed must not remove newer reception card');
  assert.equal(cards[0].dataset.phase, 'delta');
  assert.equal(cards[0].querySelectorAll('.steer-reception-body')[0].textContent, '新流内容');
});
