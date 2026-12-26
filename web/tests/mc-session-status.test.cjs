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
    contains(target) {
      let cur = target;
      while (cur) {
        if (cur === this) return true;
        cur = cur.parentNode;
      }
      return false;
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
      if (type) return (this.listeners.get(type) || new Set()).size;
      let total = 0;
      for (const set of this.listeners.values()) total += set.size;
      return total;
    }
    dispatchEvent(event) {
      const evt = {
        type: event.type,
        key: event.key,
        repeat: Boolean(event.repeat),
        relatedTarget: event.relatedTarget || null,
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
  let disposedCount = 0;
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
      disposedCount += 1;
    };
  }
  function setLocale(next) {
    locale = next;
    for (const rec of active.values()) apply(rec);
  }
  return {
    bind,
    setLocale,
    activeCount: () => active.size,
    disposedCount: () => disposedCount,
  };
}

function loadFactory() {
  const source = fs.readFileSync('web/mc-session-status.js', 'utf8');
  const context = { Object, Map, Set, Array, String, Boolean, Promise };
  context.globalThis = context;
  vm.createContext(context);
  vm.runInContext(source, context);
  assert.equal(typeof context.createMcSessionStatus, 'function');
  return context.createMcSessionStatus;
}

const L = key => Object.freeze({ key });
const base = Object.freeze({ version: 1, subject: 'ref-A', revision: 'v7', busy: false });
const sampleA = Object.freeze({
  ...base,
  workspace: L('local'),
  state: 'approval',
  status: L('awaitingApproval'),
  accessible: L('attentionForA'),
  actions: Object.freeze([Object.freeze({ id: 'open', label: L('details'), enabled: true })]),
});

test('two independent rows keep isolated subjects and ignore stale buttons', () => {
  const create = loadFactory();
  const domA = createFakeDom();
  const domB = createFakeDom();
  const binderA = createBinder();
  const binderB = createBinder();
  const observed = [];
  const emit = event => observed.push(event);

  const viewA = create(domA.root, { bind: binderA.bind, emit });
  const viewB = create(domB.root, { bind: binderB.bind, emit });
  viewA.update(sampleA);
  viewB.update(Object.freeze({
    version: 1,
    subject: 'ref-B',
    revision: 'v3',
    busy: false,
    workspace: L('isolated'),
    state: 'running',
    status: L('working'),
    accessible: L('runningB'),
  }));

  const rootA = domA.root.children[0];
  const rootB = domB.root.children[0];
  assert.equal(rootA.getAttribute('data-state'), 'approval');
  assert.equal(rootB.getAttribute('data-state'), 'running');
  assert.equal(domB.root.queryByClass('mc-session-status__action').length, 0);

  const btnA = domA.root.queryByClass('mc-session-status__action')[0];
  assert.ok(btnA);
  btnA.click();
  assert.deepEqual(observed.map(e => ({ ...e })), [{ kind: 'attention', subject: 'ref-A', revision: 'v7', id: 'open' }]);

  // A 从 approval 转为 completed，操作消失后点击旧按钮零事件。
  viewA.update(Object.freeze({
    version: 1,
    subject: 'ref-A',
    revision: 'v8',
    busy: false,
    workspace: L('local'),
    state: 'completed',
    status: L('done'),
    accessible: L('doneA'),
    actions: Object.freeze([]),
  }));
  assert.equal(domA.root.queryByClass('mc-session-status__action').length, 0);
  btnA.dispatchEvent({ type: 'click' });
  btnA.dispatchEvent({ type: 'keydown', key: 'Enter' });
  assert.equal(observed.length, 1);

  // 不同状态的非纯颜色符号应当彼此可区分。
  assert.notEqual(
    domA.root.queryByClass('mc-session-status__glyph')[0].textContent,
    domB.root.queryByClass('mc-session-status__glyph')[0].textContent
  );

  viewA.destroy();
  viewB.destroy();
  assert.equal(binderA.activeCount(), 0);
  assert.equal(binderB.activeCount(), 0);
});

test('unknown state, offline state, busy lock, invalid version, and duplicate IDs never emit', () => {
  const create = loadFactory();
  const { root } = createFakeDom();
  const binder = createBinder();
  const observed = [];
  const view = create(root, { bind: binder.bind, emit: e => observed.push(e) });

  // 未知状态即使携带 enabled open 也不提供可执行按钮。
  view.update(Object.freeze({ ...sampleA, state: 'mystery' }));
  assert.equal(root.queryByClass('mc-session-status__action').length, 0);

  // 断线状态只显示未知标记，不渲染动作入口。
  view.update(Object.freeze({ ...sampleA, state: 'offline', actions: Object.freeze([]) }));
  assert.equal(root.children[0].getAttribute('data-state'), 'offline');
  assert.equal(root.queryByClass('mc-session-status__action').length, 0);

  // 忙碌时按钮禁用且阻止派发。
  view.update(Object.freeze({ ...sampleA, busy: true }));
  const busyBtn = root.queryByClass('mc-session-status__action')[0];
  assert.equal(busyBtn.disabled, true);
  assert.equal(busyBtn.getAttribute('aria-disabled'), 'true');
  busyBtn.dispatchEvent({ type: 'click' });
  busyBtn.dispatchEvent({ type: 'keydown', key: 'Enter' });
  assert.equal(observed.length, 0);

  // 重复动作 ID 不可激活。
  view.update(Object.freeze({
    ...sampleA,
    actions: Object.freeze([
      Object.freeze({ id: 'open', label: L('details'), enabled: true }),
      Object.freeze({ id: 'open', label: L('details'), enabled: true }),
    ]),
  }));
  assert.equal(root.queryByClass('mc-session-status__action').length, 0);

  // 换目标后旧按钮失效；无效版本不复用旧目标。
  view.update(sampleA);
  const oldBtn = root.queryByClass('mc-session-status__action')[0];
  view.update(Object.freeze({ ...sampleA, subject: 'ref-NEW', revision: 'v9' }));
  oldBtn.dispatchEvent({ type: 'click' });
  assert.equal(observed.length, 0);

  view.update(Object.freeze({ ...sampleA, version: 2 }));
  assert.equal(root.children[0].hidden, true);
  assert.equal(root.queryByClass('mc-session-status__action').length, 0);
  oldBtn.dispatchEvent({ type: 'click' });
  assert.equal(observed.length, 0);

  view.destroy();
  assert.equal(binder.activeCount(), 0);
});

test('repeated update keeps listeners bounded, language switch preserves focus, keyboard emits once, destroy is idempotent', async () => {
  const create = loadFactory();
  const { doc, root } = createFakeDom();
  const binder = createBinder();
  const observed = [];
  const view = create(root, { bind: binder.bind, emit: e => observed.push(e) });

  view.update(sampleA);
  const btn = root.queryByClass('mc-session-status__action')[0];
  btn.focus();
  assert.equal(doc.activeElement, btn);

  for (let i = 0; i < 5; i += 1) {
    view.update(Object.freeze({ ...sampleA, revision: 'v' + (10 + i) }));
  }
  assert.equal(btn.listenerCount('click'), 1);
  assert.equal(btn.listenerCount('keydown'), 1);
  assert.equal(binder.activeCount(), 4); // workspace, status, textContent, aria-label

  binder.setLocale('zh-Hans');
  assert.equal(doc.activeElement, btn);
  assert.equal(btn.textContent, 'zh-Hans:details');

  // 键盘 Enter + 紧随合成 click 只发一次；repeat 忽略；微任务后鼠标 click 可再次触发。
  btn.dispatchEvent({ type: 'keydown', key: 'Enter', repeat: true });
  assert.equal(observed.length, 0);
  btn.dispatchEvent({ type: 'keydown', key: 'Enter' });
  btn.dispatchEvent({ type: 'click' });
  assert.equal(observed.length, 1);
  assert.equal(observed[0].revision, 'v14');

  await Promise.resolve();
  btn.click();
  assert.equal(observed.length, 2);

  // 销毁两次幂等，不删除外部 root，销毁后 update 与旧事件无副作用。
  view.destroy();
  view.destroy();
  assert.equal(root.children.length, 0);
  assert.equal(binder.activeCount(), 0);
  view.update(sampleA);
  assert.equal(root.children.length, 0);
  btn.dispatchEvent({ type: 'click' });
  assert.equal(observed.length, 2);
});
