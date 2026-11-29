const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

function createHarness() {
  const nodesById = new Map();
  const makeNode = (tag, cls = '', text = '') => {
    const node = {
      tag,
      className: cls,
      children: [],
      attributes: {},
      hidden: false,
      disabled: false,
      checked: false,
      value: '',
      _text: typeof text === 'function' ? text() : (text || ''),
      get textContent() { return this._text; },
      set textContent(v) { this._text = String(v ?? ''); },
      append(...items) { this.children.push(...items); },
      appendChild(item) { this.children.push(item); return item; },
      replaceChildren(...items) { this.children = [...items]; },
      setAttribute(name, val) { this.attributes[name] = String(val); },
      getClientRects() { return [{}]; },
      set id(val) { this._id = val; nodesById.set(val, this); },
      get id() { return this._id; },
    };
    return node;
  };

  for (const id of [
    'model-activation-settings-summary',
    'model-activation-settings-vendors',
    'model-activation-settings',
    'model-activation-settings-error',
    'model-activation-settings-status',
  ]) {
    const node = makeNode('div');
    node.id = id;
  }

  let dialogCapture = null;
  const rpcCalls = [];
  const context = {
    el: makeNode,
    document: { getElementById: (id) => nodesById.get(id) || null },
    dom: { 'settings-dialog': {} },
    pageIsOpen: () => true,
    CLATI18n: {
      msg: (key, args) => key + (args && Object.keys(args).length ? JSON.stringify(args) : ''),
      bind: (node, prop, fn) => { node[prop] = fn(); },
    },
    CLATDialog: {
      panel: (title, form) => new Promise((resolve) => {
        dialogCapture = { title, form, close: resolve };
      }),
    },
    rpc: async (method, params) => {
      rpcCalls.push({ method, params });
      if (method === 'model.activation.get') {
        return {
          settings: { mode: 'off', interval_hours: 1, vendors: [] },
          vendors: [
            { id: 'glm:bigmodel', vendor: 'GLM Coding Plan', entry: 'bigmodel', model: 'glm-5.3-flash', configured: true, quota_ready: true, quota_auth: null, status: {} },
            { id: 'kimi', vendor: 'Kimi Coding Plan', entry: null, model: 'kimi-for-coding', configured: false, quota_ready: false, quota_auth: null, status: {} },
          ],
        };
      }
      return { saved: true };
    },
  };
  vm.createContext(context);
  vm.runInContext(fs.readFileSync('web/workflow-view.js', 'utf8'), context);
  return { context, nodesById, rpcCalls, getDialog: () => dialogCapture };
}

function walk(node, visit) {
  visit(node);
  for (const child of node.children || []) walk(child, visit);
}

test('renders off, auto, and scheduled summaries with auto-selected flash models', () => {
  const { context, nodesById } = createHarness();
  const vendors = [
    { id: 'glm:bigmodel', vendor: 'GLM Coding Plan', entry: 'bigmodel', model: 'glm-5.3-flash', configured: true, quota_ready: true, status: {} },
    { id: 'opencode', vendor: 'OpenCode Go', entry: null, model: 'deepseek-v4.1-flash', configured: true, quota_ready: true, quota_auth: null, status: { last_outcome: 'skipped_active' } },
  ];

  context.renderModelActivationSettings({
    settings: { mode: 'off', interval_hours: 1, vendors: [] },
    vendors,
  });
  assert.equal(nodesById.get('model-activation-settings-summary').textContent, 'activation.summary_off');
  assert.equal(nodesById.get('model-activation-settings-vendors').hidden, true);
  assert.equal(nodesById.get('model-activation-settings').textContent, 'activation.configure');

  context.renderModelActivationSettings({
    settings: { mode: 'scheduled', interval_hours: 2, vendors: ['glm:bigmodel', 'opencode'] },
    vendors,
  });
  assert.equal(
    nodesById.get('model-activation-settings-summary').textContent,
    'activation.summary_scheduled{"count":2,"hours":2}',
  );
  const list = nodesById.get('model-activation-settings-vendors');
  assert.equal(list.hidden, false);
  assert.equal(list.children.length, 2);
  assert.equal(list.children[0].children[0].textContent, 'GLM Coding Plan · BigModel');
  assert.ok(list.children[0].children[1].textContent.includes('glm-5.3-flash'));
  assert.ok(list.children[1].children[1].textContent.includes('activation.status_skipped'));
  assert.equal(nodesById.get('model-activation-settings').textContent, 'activation.edit');
});

test('activation panel saves changes live without confirm buttons and guards empty vendor enablement', async () => {
  const { context, getDialog, rpcCalls, nodesById } = createHarness();
  const editPromise = context.editModelActivationSettings();
  await new Promise((r) => setImmediate(r));

  const dialog = getDialog();
  assert.ok(dialog);
  assert.equal(dialog.form.className, 'activation-editor');
  const radios = [];
  const checkboxes = [];
  let intervalRow = null;
  let intervalSelect = null;
  walk(dialog.form, (node) => {
    if (node.tag === 'input' && node.type === 'radio') radios.push(node);
    if (node.tag === 'input' && node.type === 'checkbox') checkboxes.push(node);
    if (node.className === 'activation-interval-row') intervalRow = node;
    if (node.tag === 'select') intervalSelect = node;
  });

  // 默认关闭时隐藏整点间隔选择器，未配置厂商不可选。
  assert.equal(intervalRow.hidden, true);
  assert.equal(checkboxes.find((c) => c.value === 'kimi').disabled, true);
  assert.equal(checkboxes.find((c) => c.value === 'glm:bigmodel').disabled, false);

  // 切换到定时激活但未勾选厂商：展开间隔选择器，提示选择厂商，不发出无效保存 RPC。
  const scheduledRadio = radios.find((r) => r.value === 'scheduled');
  scheduledRadio.checked = true;
  scheduledRadio.onchange();
  await new Promise((r) => setImmediate(r));
  assert.equal(intervalRow.hidden, false);
  assert.equal(rpcCalls.filter((c) => c.method === 'model.activation.set').length, 0);

  // 勾选 GLM Coding Plan → 立即自动保存！
  const glmBox = checkboxes.find((c) => c.value === 'glm:bigmodel');
  glmBox.checked = true;
  glmBox.onchange();
  await new Promise((r) => setImmediate(r));

  let setCalls = rpcCalls.filter((c) => c.method === 'model.activation.set');
  assert.equal(setCalls.length, 1);
  assert.deepEqual(JSON.parse(JSON.stringify(setCalls[0].params)), {
    settings: { mode: 'scheduled', interval_hours: 1, vendors: ['glm:bigmodel'] },
  });

  // 改选每 3 小时整点 → 立即自动保存并实时同步卡片摘要！
  intervalSelect.value = '3';
  intervalSelect.onchange();
  await new Promise((r) => setImmediate(r));

  setCalls = rpcCalls.filter((c) => c.method === 'model.activation.set');
  assert.equal(setCalls.length, 2);
  assert.deepEqual(JSON.parse(JSON.stringify(setCalls[1].params)), {
    settings: { mode: 'scheduled', interval_hours: 3, vendors: ['glm:bigmodel'] },
  });
  assert.equal(
    nodesById.get('model-activation-settings-summary').textContent,
    'activation.summary_scheduled{"count":1,"hours":3}',
  );

  dialog.close();
  await editPromise;
});
