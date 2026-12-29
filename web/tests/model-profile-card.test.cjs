const {test} = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

function element(tag, cls, text) {
  const node = {
    tag,
    className: cls || '',
    text: typeof text === 'function' ? text() : text,
    textContent: typeof text === 'function' ? text() : (text ?? ''),
    children: [],
    handlers: {},
    dataset: {},
    style: {
      vars: {},
      setProperty(key, val) { this.vars[key] = val; },
    },
    hidden: false,
    disabled: false,
    checked: false,
    _value: '',
    type: '',
    get value() { return this.tag === 'select' ? (this._value || this.options[0]?.value || '') : this._value; },
    set value(next) { this._value = next; },
    classList: {
      toggle(name, force) {
        const names = new Set(node.className.split(' ').filter(Boolean));
        const on = force === undefined ? !names.has(name) : Boolean(force);
        if (on) names.add(name); else names.delete(name);
        node.className = [...names].join(' ');
        return on;
      },
    },
    append(...items) { for (const item of items) item.parent = this; this.children.push(...items); },
    appendChild(item) { this.append(item); },
    replaceChildren(...items) { for (const item of items) item.parent = this; this.children = [...items]; },
    addEventListener(event, handler) { this.handlers[event] = handler; },
    removeAttribute() {},
    setAttribute() {},
    remove() { if (this.parent) this.parent.children = this.parent.children.filter((child) => child !== this); },
    querySelector(selector) { return this.querySelectorAll(selector)[0] || null; },
    querySelectorAll(selector) {
      const className = selector.startsWith('.') ? selector.slice(1) : '';
      const match = (item) => {
        const hit = className
          ? (item.className || '').split(' ').includes(className)
          : item.tag === selector;
        return (hit ? [item] : []).concat((item.children || []).flatMap(match));
      };
      return (this.children || []).flatMap(match);
    },
    click() { return this.handlers.click?.(); },
    dispatch(event) { return this.handlers[event]?.({ currentTarget: this, target: this }); },
  };
  Object.defineProperty(node, 'options', { get() { return node.children.filter((child) => child.tag === 'option'); } });
  return node;
}

function harness() {
  const host = element('div');
  const calls = [];
  const scope = {
    el: element,
    svgIcon: (name) => element('svg', '', name),
    modelCapabilityName: (name) => name,
    settingsUi: (key) => key,
    modelField: (name) => name === 'profiles' ? host : element('div'),
    loadModelProfile: (name) => calls.push(['edit', name]),
    refreshModelSettings: async () => {},
    refreshWorkbench: async () => {},
    modelAction: (_button, action) => action(),
    CLATDialog: { confirm: async () => true },
    CLATI18n: {
      attribute() {},
      bind(node, prop, read) { if (typeof read === 'function') node[prop] = read(); },
      msg: (_key, _args, fallback) => fallback || _key,
      error: (message) => new Error(message),
    },
    revealedKeys: new WeakMap(),
    document: { getElementById: () => element('p') },
    navigator: {},
    rpc: async (method, params) => {
      calls.push([method, params]);
      if (method === 'model.profile.get') {
        return { protocol: 'open_ai_compatible', model: 'SCNet-Max', endpoint: 'https://profile-card.invalid/api/llm/v1', request_path: '/chat/completions' };
      }
      return {};
    },
  };
  vm.createContext(scope);
  vm.runInContext(fs.readFileSync('web/settings-models.js', 'utf8'), scope);
  return { host, calls, scope };
}

test('a saved profile card matches the vendor controls and keeps a typed key on activate', async () => {
  const { host, calls, scope } = harness();
  scope.renderSettingsProfiles({
    active_profile: 'SCNET',
    profile_cards: [{ name: 'SCNET', model: 'SCNet-Max', models: ['SCNet-Max', 'SCNet-Lite'], credential_set: true }],
  });
  const card = host.children[0];
  assert.equal(card.className, 'settings-card model-profile is-current');
  const select = card.querySelector('select');
  assert.deepEqual(select.options.map((option) => option.value), ['SCNet-Max', 'SCNet-Lite']);
  select.value = 'SCNet-Lite';
  const tools = card.querySelector('.model-profile-tools').children.map((button) => button.children[0].text);
  assert.deepEqual(tools, ['edit', 'trash']);
  assert.equal(card.querySelectorAll('svg').some((icon) => icon.text === 'plus'), false);
  const keyIcons = card.querySelector('.model-key-actions').children.map((button) => button.children[0].text);
  assert.deepEqual(keyIcons, ['eye', 'copy', 'trash']);
  const input = card.querySelector('input');
  assert.equal(input.value, '**********');
  input.value = 'sk-typed';
  await card.querySelector('.secondary').click();
  assert.deepEqual(calls.map((call) => call[0]), ['model.profile.get', 'model.profile.save', 'model.profile.activate']);
  assert.equal(calls[1][1].api_key, 'sk-typed');
  assert.equal(calls[1][1].model, 'SCNet-Max');
  assert.equal(calls[2][1].model, 'SCNet-Lite');
  // 外层自定义档案卡片与内置厂商卡片保持一致：不堆叠上下文滑块、思考开关等编辑控件。
  assert.equal(card.querySelector('.model-profile-params'), null);
  assert.equal(card.querySelector('.model-context-control'), null);
  assert.equal(card.querySelector('.settings-switch'), null);
});

test('context window control supports slider stops, milestones, and click-to-edit exact tokens', () => {
  const { scope } = harness();
  const committed = [];
  const control = scope.createContextWindowControl({
    showExactInput: true,
    onCommit: (tokens) => committed.push(tokens),
  });
  control.sync(200_000);
  assert.equal(control.getValue(), 200_000);
  assert.equal(control.output.textContent, '200K');
  assert.equal(control.exact.hidden, true);
  const milestones = control.element.querySelectorAll('.model-context-milestone');
  assert.deepEqual(milestones.map((item) => item.textContent), ['128K', '200K', '400K', '1M', '2M']);
  assert.equal(milestones[1].dataset.active, 'true');

  // 点击数值胶囊就地输入精确 token 数，回车后提交并收起输入框。
  control.output.click();
  assert.equal(control.output.hidden, true);
  assert.equal(control.exact.hidden, false);
  control.exact.value = '131072';
  control.exact.dispatch('input');
  control.exact.handlers.keydown({ key: 'Enter', preventDefault() {} });
  assert.equal(control.exact.hidden, true);
  assert.equal(control.output.hidden, false);
  assert.equal(control.getValue(), 131_072);
  assert.equal(control.output.textContent, '128K');
  assert.deepEqual(committed, [131_072]);

  // 点击 1M 里程碑同步并触发 onCommit。
  milestones[3].click();
  assert.equal(control.getValue(), 1_000_000);
  assert.equal(control.output.textContent, '1M');
  assert.deepEqual(committed, [131_072, 1_000_000]);

  // 拖到 0（自动）提交 null。
  control.range.value = '0';
  control.range.dispatch('change');
  assert.equal(control.getValue(), null);
  assert.equal(control.output.textContent, 'Auto');
  assert.deepEqual(committed, [131_072, 1_000_000, null]);
});

test('profile model list editor manages multiple heterogeneous models independently', () => {
  const { scope } = harness();
  const listHost = element('div');
  const countBadge = element('span');
  const editor = scope.createProfileModelListEditor(listHost, countBadge);
  editor.reset([
    {
      id: 'DeepSeek-V4',
      model_family: 'deepseek',
      max_context_tokens: 1_000_000,
      output_limit: 131_072,
      thinking_enabled: true,
      thinking_levels: ['low', 'high', 'max'],
      thinking_level: 'max',
    },
    {
      id: 'GLM-5.3',
      model_family: null,
      max_context_tokens: 400_000,
      output_limit: 65_536,
      thinking_enabled: true,
      thinking_levels: ['low', 'high', 'max'],
      thinking_level: 'high',
    },
    {
      id: 'Qwen3.8-Flash',
      model_family: null,
      max_context_tokens: 200_000,
      output_limit: 32_768,
      thinking_enabled: false,
      thinking_levels: [],
      thinking_level: null,
    },
  ]);
  assert.equal(countBadge.textContent, '3');

  // 添加第 4 个开源模型（关闭思考、自定义输出 12000）。
  const added = editor.addModel({}, true);
  added.idInput.value = 'Llama-4-Scout';
  added.outputSelect.value = 'custom';
  added.outputSelect.dispatch('change');
  added.outputCustom.value = '12000';
  assert.equal(countBadge.textContent, '4');

  const plain = (value) => JSON.parse(JSON.stringify(value));
  assert.deepEqual(plain(editor.read()), [
    {
      id: 'DeepSeek-V4',
      model_family: 'deepseek',
      max_context_tokens: 1_000_000,
      output_limit: 131_072,
      custom_thinking: true,
      thinking_level: 'max',
    },
    {
      id: 'GLM-5.3',
      model_family: null,
      max_context_tokens: 400_000,
      output_limit: 65_536,
      custom_thinking: true,
      thinking_level: 'high',
    },
    {
      id: 'Qwen3.8-Flash',
      model_family: null,
      max_context_tokens: 200_000,
      output_limit: 32_768,
      custom_thinking: false,
      thinking_level: null,
    },
    {
      id: 'Llama-4-Scout',
      model_family: null,
      max_context_tokens: 128_000,
      output_limit: 12_000,
      custom_thinking: false,
      thinking_level: null,
    },
  ]);

  // 重复模型 ID 必须拦截。
  const dup = editor.addModel({ id: 'GLM-5.3' });
  assert.throws(() => editor.read(), /Duplicate model ID/);
  dup.removeBtn.click();
  assert.equal(countBadge.textContent, '4');

  // 删除到只剩 1 个模型时禁用删除按钮。
  while (editor.getRows().length > 1) editor.getRows()[editor.getRows().length - 1].removeBtn.click();
  assert.equal(countBadge.textContent, '1');
  assert.equal(editor.getRows()[0].removeBtn.disabled, true);
});
