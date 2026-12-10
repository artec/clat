const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

function element(tag, className = '') {
  const node = {
    tag,
    id: '',
    className,
    hidden: false,
    disabled: false,
    dataset: {},
    style: { setProperty() {} },
    children: [],
    parent: null,
    get parentElement() { return this.parent; },
    classList: {
      toggle(name, force) {
        const names = node.className.split(/\s+/).filter(Boolean);
        const on = force === undefined ? !names.includes(name) : Boolean(force);
        node.className = [...names.filter(part => part !== name), ...(on ? [name] : [])].join(' ');
        return on;
      },
      contains(name) { return node.className.split(/\s+/).includes(name); },
    },
    setAttribute(name, value) { if (name === 'id') node.id = String(value); },
    append(...kids) {
      for (const kid of kids) {
        kid.parent = node;
        node.children.push(kid);
      }
    },
    before(kid) {
      const parent = node.parent;
      const index = parent.children.indexOf(node);
      kid.parent = parent;
      parent.children.splice(index, 0, kid);
    },
    querySelector(selector) {
      const want = selector.startsWith('.') ? selector.slice(1) : selector;
      const walk = current => {
        if (current.className.split(/\s+/).includes(want)) return current;
        for (const child of current.children) {
          const found = walk(child);
          if (found) return found;
        }
        return null;
      };
      for (const child of node.children) {
        const found = walk(child);
        if (found) return found;
      }
      return null;
    },
    addEventListener() {},
  };
  return node;
}

function controlOrder(root) {
  const ids = [];
  const walk = node => {
    if (node.id) ids.push(node.id);
    for (const child of node.children) walk(child);
  };
  walk(root);
  return ids.filter(id => ['pending-input-trigger', 'cancel', 'send'].includes(id));
}

function visibleControls(root) {
  const ids = [];
  const walk = (node, hidden) => {
    const concealed = hidden || node.hidden || node.classList.contains('hidden');
    if (!concealed && ['pending-input-trigger', 'cancel', 'send'].includes(node.id)) ids.push(node.id);
    for (const child of node.children) walk(child, concealed);
  };
  walk(root, false);
  return ids;
}

test('the queue stays left of both send and stop', () => {
  const actions = element('div', 'composer-actions');
  const submit = element('div', 'composer-submit');
  const cancel = element('button', 'send-button hidden');
  const send = element('button', 'send-button');
  cancel.id = 'cancel';
  send.id = 'send';
  submit.append(cancel, send);
  actions.append(submit);
  const state = { workbench: { methods: ['input.submit'] }, runActive: false };
  const scope = {
    state,
    composerGoalDraft: null,
    el: element,
    svgIcon: () => element('svg'),
    document: { addEventListener() {}, activeElement: null },
    CLATI18n: { attribute() {}, onChange() {}, msg: key => key },
    attachComposerPopup: () => ({ toggle() {}, close() {} }),
    clearRoundFollowups() {},
    rememberInputReferences() {},
    reconcileOptimisticSteering() {},
    inputPreviews: new Map(),
    dom: { send, cancel, prompt: { addEventListener() {} }, app: { dataset: {} } },
  };
  vm.runInNewContext(fs.readFileSync('web/pending-inputs.js', 'utf8'), scope);
  scope.installPendingInputs();
  scope.renderPendingInputs({ items: [{ id: 'q', phase: 'queued', version: 1 }], paused: false, interrupting: false });
  assert.deepEqual(controlOrder(actions), ['pending-input-trigger', 'cancel', 'send']);
  assert.deepEqual(visibleControls(actions), ['pending-input-trigger', 'send']);

  state.runActive = true;
  scope.syncInputSubmitButtons();
  assert.deepEqual(controlOrder(actions), ['pending-input-trigger', 'cancel', 'send']);
  assert.deepEqual(visibleControls(actions), ['pending-input-trigger', 'cancel']);
});
