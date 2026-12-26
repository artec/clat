const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

function createFakeDom() {
  let doc;
  class FakeElement {
    constructor(tagName) {
      this.tagName = String(tagName).toUpperCase();
      this.ownerDocument = doc;
      this.className = '';
      this.id = '';
      this.type = '';
      this.hidden = false;
      this.disabled = false;
      this.children = [];
      this.parentNode = null;
      this.attributes = new Map();
      this.listeners = new Map();
      this._textContent = '';
    }
    get textContent() {
      if (this.children.length === 0) return this._textContent;
      return this._textContent + this.children.map(c => c.textContent).join('');
    }
    set textContent(value) {
      this._textContent = value == null ? '' : String(value);
      for (const child of this.children) child.parentNode = null;
      this.children = [];
    }
    append(...nodes) {
      for (const node of nodes) {
        if (node.parentNode && node.parentNode !== this) {
          node.parentNode.removeChild(node);
        } else if (node.parentNode === this) {
          this.children = this.children.filter(item => item !== node);
        }
        node.parentNode = this;
        this.children.push(node);
      }
    }
    removeChild(node) {
      const idx = this.children.indexOf(node);
      if (idx >= 0) {
        this.children.splice(idx, 1);
        node.parentNode = null;
      }
      return node;
    }
    setAttribute(name, value) {
      this.attributes.set(name, String(value));
    }
    getAttribute(name) {
      return this.attributes.has(name) ? this.attributes.get(name) : null;
    }
    removeAttribute(name) {
      this.attributes.delete(name);
    }
    addEventListener(type, fn) {
      if (!this.listeners.has(type)) this.listeners.set(type, new Set());
      this.listeners.get(type).add(fn);
    }
    removeEventListener(type, fn) {
      const set = this.listeners.get(type);
      if (set) set.delete(fn);
    }
    listenerCount(type) {
      return (this.listeners.get(type) || new Set()).size;
    }
    dispatchEvent(event) {
      const evt = {
        type: event.type,
        key: event.key,
        repeat: Boolean(event.repeat),
        target: this,
        defaultPrevented: false,
        preventDefault() { this.defaultPrevented = true; },
      };
      let cur = this;
      while (cur) {
        const set = cur.listeners.get(evt.type);
        if (set) {
          for (const fn of [...set]) fn(evt);
        }
        cur = cur.parentNode;
      }
      return !evt.defaultPrevented;
    }
    click() {
      if (this.disabled) return;
      this.dispatchEvent({ type: 'click' });
    }
    focus() {
      doc.activeElement = this;
    }
    queryByClass(cls) {
      const found = [];
      const walk = node => {
        if (node.className.split(/\s+/).includes(cls)) found.push(node);
        for (const child of node.children) walk(child);
      };
      walk(this);
      return found;
    }
  }
  doc = {
    activeElement: null,
    createElement: tag => new FakeElement(tag),
  };
  return { doc, root: new FakeElement('div') };
}

function createBinder() {
  const active = new Map();
  let nextId = 0;
  let locale = 'en';
  const render = label => (label && label.key ? `${locale}:${label.key}` : String(label));
  function apply(rec) {
    const text = render(rec.label);
    if (rec.prop === 'textContent') rec.node.textContent = text;
    else rec.node.setAttribute(rec.prop, text);
  }
  function bind(node, prop, label) {
    const id = ++nextId;
    const rec = { id, node, prop, label, alive: true };
    active.set(id, rec);
    apply(rec);
    return () => {
      if (!rec.alive) return;
      rec.alive = false;
      active.delete(id);
    };
  }
  function setLocale(next) {
    locale = next;
    for (const rec of active.values()) apply(rec);
  }
  return { bind, setLocale, activeCount: () => active.size };
}

function loadFactory() {
  const source = fs.readFileSync('web/mc-review-card.js', 'utf8');
  const context = { Object, Map, Set, Array, String, Boolean, Math, Promise };
  context.globalThis = context;
  vm.createContext(context);
  vm.runInContext(source, context);
  assert.equal(typeof context.createMcReviewCard, 'function');
  return context.createMcReviewCard;
}

const L = key => Object.freeze({ key });
const sampleB3 = Object.freeze({
  version: 1,
  subject: 'result-C',
  revision: 'v7',
  busy: false,
  title: L('review'),
  workspace: 'clat / feature-a',
  summary: L('changeSummary'),
  validation: L('checksUnknown'),
  notice: L('localChanged'),
  actions: Object.freeze([
    Object.freeze({ id: 'diff', label: L('diff'), enabled: true }),
    Object.freeze({ id: 'bringBack', label: L('bringBack'), enabled: false, hint: L('reviewConflict') }),
  ]),
});

test('conflict allows diff while blocking bringBack and exposing hint; HTML in workspace renders as plain text', () => {
  const create = loadFactory();
  const { doc, root } = createFakeDom();
  const binder = createBinder();
  const observed = [];
  const view = create(root, { bind: binder.bind, emit: e => observed.push(e) });

  view.update(Object.freeze({
    ...sampleB3,
    workspace: '/tmp/<img src=x onerror=alert(1)>/feature-a',
  }));
  const workspaceNode = root.queryByClass('mc-review-card__workspace')[0];
  assert.equal(workspaceNode.textContent, '/tmp/<img src=x onerror=alert(1)>/feature-a');
  assert.equal(workspaceNode.children.length, 0);

  const buttons = root.queryByClass('mc-review-card__action');
  assert.equal(buttons.length, 2);
  assert.equal(buttons[0].disabled, false);
  assert.equal(buttons[1].disabled, true);
  assert.equal(buttons[1].getAttribute('aria-disabled'), 'true');
  assert.equal(root.queryByClass('mc-review-card__hint')[1].textContent, 'en:reviewConflict');

  buttons[1].dispatchEvent({ type: 'click' });
  buttons[1].dispatchEvent({ type: 'keydown', key: 'Enter' });
  assert.equal(observed.length, 0);

  buttons[0].click();
  assert.deepEqual(observed.map(e => ({ ...e })), [{ kind: 'review', subject: 'result-C', revision: 'v7', id: 'diff' }]);

  // 含 cleanup 时不自动聚焦破坏性操作，且与查看操作有 tone 区分。
  view.update(Object.freeze({
    ...sampleB3,
    revision: 'v8',
    actions: Object.freeze([
      Object.freeze({ id: 'diff', label: L('diff'), enabled: true }),
      Object.freeze({ id: 'directory', label: L('directory'), enabled: true }),
      Object.freeze({ id: 'cleanup', label: L('cleanup'), enabled: true }),
    ]),
  }));
  const updatedButtons = root.queryByClass('mc-review-card__action');
  assert.equal(updatedButtons[0].getAttribute('data-tone'), 'view');
  assert.equal(updatedButtons[2].getAttribute('data-tone'), 'danger');
  assert.notEqual(doc.activeElement, updatedButtons[2]);

  // 展示失败提示后仍可查看成果。
  view.update(Object.freeze({
    ...sampleB3,
    revision: 'v9',
    notice: L('applyFailed'),
    actions: Object.freeze([
      Object.freeze({ id: 'diff', label: L('diff'), enabled: true }),
      Object.freeze({ id: 'directory', label: L('directory'), enabled: true }),
    ]),
  }));
  assert.equal(root.queryByClass('mc-review-card__notice')[0].textContent, 'en:applyFailed');
  root.queryByClass('mc-review-card__action')[1].click();
  assert.equal(observed.at(-1).id, 'directory');

  view.destroy();
  assert.equal(binder.activeCount(), 0);
});

test('busy lock, unknown/duplicate actions, subject replacement, invalid version, language switch focus, keyboard single emit, two instances, destroy idempotent', async () => {
  const create = loadFactory();
  const { doc, root } = createFakeDom();
  const binder = createBinder();
  const observed = [];
  const view = create(root, { bind: binder.bind, emit: e => observed.push(e) });

  view.update(sampleB3);
  const diffBtn = root.queryByClass('mc-review-card__action')[0];
  diffBtn.focus();

  // 重复 update + 切语言保持焦点且不累加监听。
  view.update(Object.freeze({ ...sampleB3, revision: 'v8' }));
  view.update(Object.freeze({ ...sampleB3, revision: 'v9' }));
  assert.equal(diffBtn.listenerCount('click'), 1);
  binder.setLocale('zh-Hans');
  assert.equal(doc.activeElement, diffBtn);
  assert.equal(diffBtn.textContent, 'zh-Hans:diff');

  // 键盘 Enter + 紧随 click 只发一次。
  diffBtn.dispatchEvent({ type: 'keydown', key: 'Enter' });
  diffBtn.dispatchEvent({ type: 'click' });
  assert.equal(observed.length, 1);
  assert.equal(observed[0].revision, 'v9');
  await Promise.resolve();

  // busy 锁定全部动作。
  view.update(Object.freeze({ ...sampleB3, busy: true, revision: 'v10' }));
  assert.ok(root.queryByClass('mc-review-card__action').every(b => b.disabled));
  diffBtn.dispatchEvent({ type: 'click' });
  assert.equal(observed.length, 1);

  // 未知动作与重复 ID 被忽略。
  const dup = Object.freeze({ id: 'bringBack', label: L('bringBack'), enabled: true });
  view.update(Object.freeze({
    ...sampleB3,
    revision: 'v11',
    actions: Object.freeze([
      Object.freeze({ id: 'diff', label: L('diff'), enabled: true }),
      Object.freeze({ id: 'unknownAction', label: L('other'), enabled: true }),
      dup,
      dup,
    ]),
  }));
  assert.equal(root.queryByClass('mc-review-card__action').length, 1);

  // 替换目标后旧按钮失效。
  const oldBtn = root.queryByClass('mc-review-card__action')[0];
  view.update(Object.freeze({ ...sampleB3, subject: 'result-D', revision: 'v1' }));
  oldBtn.dispatchEvent({ type: 'click' });
  assert.equal(observed.length, 1);

  // 无效版本不复用旧目标。
  view.update(Object.freeze({ ...sampleB3, version: 0 }));
  assert.equal(root.children[0].hidden, true);
  oldBtn.dispatchEvent({ type: 'click' });
  assert.equal(observed.length, 1);

  // 两个实例并存互不影响。
  const otherDom = createFakeDom();
  const otherBinder = createBinder();
  const otherView = create(otherDom.root, { bind: otherBinder.bind, emit: e => observed.push(e) });
  otherView.update(sampleB3);

  view.destroy();
  view.destroy();
  assert.equal(root.children.length, 0);
  assert.equal(binder.activeCount(), 0);
  view.update(sampleB3);
  assert.equal(root.children.length, 0);

  otherDom.root.queryByClass('mc-review-card__action')[0].click();
  assert.equal(observed.length, 2);
  assert.equal(observed[1].subject, 'result-C');
  otherView.destroy();
  assert.equal(otherBinder.activeCount(), 0);
});
