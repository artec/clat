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
      return (this.listeners.get(type) || new Set()).size;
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
  return { doc, root: new FakeElement('div'), outside: new FakeElement('button') };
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
  const source = fs.readFileSync('web/mc-workspace-picker.js', 'utf8');
  const context = { Object, Map, Set, Array, String, Boolean, Math, Promise };
  context.globalThis = context;
  vm.createContext(context);
  vm.runInContext(source, context);
  assert.equal(typeof context.createMcWorkspacePicker, 'function');
  return context.createMcWorkspacePicker;
}

const L = key => Object.freeze({ key });
const sampleB2 = Object.freeze({
  version: 1,
  subject: 'draft-X',
  revision: 'v7',
  busy: false,
  label: L('environment'),
  selected: 'opt0',
  notice: L('anotherWriter'),
  options: Object.freeze([
    Object.freeze({ id: 'opt0', type: 'local', label: L('local'), enabled: true }),
    Object.freeze({ id: 'opt1', type: 'new', label: L('isolated'), enabled: true, hint: L('createOnSend') }),
    Object.freeze({ id: 'opt2', type: 'existing', label: L('existing'), detail: 'feature/a', enabled: false, hint: L('unavailable') }),
    Object.freeze({ id: 'opt3', type: 'existing', label: L('existing'), detail: '<img src=x onerror=alert(1)>', enabled: true }),
  ]),
});

test('open and close emit nothing; order and details stay verbatim; keyboard choose emits once without mutating selected', async () => {
  const create = loadFactory();
  const { doc, root, outside } = createFakeDom();
  const binder = createBinder();
  const observed = [];
  const view = create(root, { bind: binder.bind, emit: e => observed.push(e) });

  view.update(sampleB2);
  const trigger = root.queryByClass('mc-workspace-picker__trigger')[0];
  const panel = root.queryByClass('mc-workspace-picker__panel')[0];
  assert.equal(trigger.hidden, false);
  assert.equal(panel.hidden, true);
  assert.equal(trigger.getAttribute('aria-expanded'), 'false');

  // 打开再按 Esc 关闭：产生零次意图且恢复触发器焦点。
  trigger.click();
  assert.equal(panel.hidden, false);
  assert.equal(trigger.getAttribute('aria-expanded'), 'true');
  trigger.dispatchEvent({ type: 'keydown', key: 'Escape' });
  assert.equal(panel.hidden, true);
  assert.equal(doc.activeElement, trigger);
  assert.equal(observed.length, 0);

  // 按传入顺序呈现 local / new / existing / existing；detail 原样文本。
  const optionButtons = root.queryByClass('mc-workspace-picker__option');
  assert.equal(optionButtons.length, 4);
  const details = root.queryByClass('mc-workspace-picker__option-detail').map(n => n.textContent);
  assert.deepEqual(details, ['', '', 'feature/a', '<img src=x onerror=alert(1)>']);
  assert.equal(optionButtons[2].disabled, true);

  // 禁用项点击与键盘均零事件。
  optionButtons[2].dispatchEvent({ type: 'click' });
  optionButtons[2].dispatchEvent({ type: 'keydown', key: 'Enter' });
  assert.equal(observed.length, 0);

  // 键盘 ArrowDown 打开并进入首个可用项，导航到第二项按 Enter 仅发一次且不自改 selected。
  trigger.dispatchEvent({ type: 'keydown', key: 'ArrowDown' });
  assert.equal(panel.hidden, false);
  assert.equal(doc.activeElement, optionButtons[0]);
  optionButtons[0].dispatchEvent({ type: 'keydown', key: 'ArrowDown' });
  assert.equal(doc.activeElement, optionButtons[1]);
  optionButtons[1].dispatchEvent({ type: 'keydown', key: 'Enter' });
  optionButtons[1].dispatchEvent({ type: 'click' });
  assert.deepEqual(observed.map(e => ({ ...e })), [{ kind: 'choose', subject: 'draft-X', revision: 'v7', id: 'opt1' }]);
  assert.equal(panel.hidden, true);
  assert.equal(doc.activeElement, trigger);
  assert.equal(optionButtons[0].getAttribute('aria-pressed'), 'true');
  assert.equal(optionButtons[1].getAttribute('aria-pressed'), 'false');

  // 局部失焦关闭弹层。
  await Promise.resolve();
  trigger.click();
  assert.equal(panel.hidden, false);
  trigger.dispatchEvent({ type: 'focusout', relatedTarget: outside });
  assert.equal(panel.hidden, true);

  view.destroy();
  assert.equal(binder.activeCount(), 0);
});

test('non-git input shows static local environment; disappearing selection never defaults to first option', () => {
  const create = loadFactory();
  const { root } = createFakeDom();
  const binder = createBinder();
  const observed = [];
  const view = create(root, { bind: binder.bind, emit: e => observed.push(e) });

  // 非 Git 输入：仅含本地一项，呈现静态当前环境，隐藏可点击触发器。
  view.update(Object.freeze({
    version: 1,
    subject: 'draft-NG',
    revision: 'v1',
    busy: false,
    label: L('environment'),
    selected: 'only',
    options: Object.freeze([Object.freeze({ id: 'only', type: 'local', label: L('local'), enabled: true })]),
  }));
  assert.equal(root.queryByClass('mc-workspace-picker__static')[0].hidden, false);
  assert.equal(root.queryByClass('mc-workspace-picker__trigger')[0].hidden, true);
  assert.equal(root.queryByClass('mc-workspace-picker__option').length, 0);

  // 选项消失时不替用户默认选第一项。
  view.update(Object.freeze({
    ...sampleB2,
    selected: 'gone',
  }));
  const buttons = root.queryByClass('mc-workspace-picker__option');
  assert.ok(buttons.every(btn => btn.getAttribute('aria-pressed') === 'false'));
  assert.equal(root.queryByClass('mc-workspace-picker__trigger')[0].queryByClass('mc-workspace-picker__value')[0].textContent, '');
  assert.equal(observed.length, 0);

  view.destroy();
});

test('subject switch closes panel and invalidates old options; language switch keeps open and focus; busy/invalid/duplicates block; destroy idempotent', () => {
  const create = loadFactory();
  const { doc, root } = createFakeDom();
  const binder = createBinder();
  const observed = [];
  const view = create(root, { bind: binder.bind, emit: e => observed.push(e) });

  view.update(sampleB2);
  const trigger = root.queryByClass('mc-workspace-picker__trigger')[0];
  const panel = root.queryByClass('mc-workspace-picker__panel')[0];
  trigger.click();
  const opt1 = root.queryByClass('mc-workspace-picker__option')[1];
  opt1.focus();

  // 同目标更新 + 切语言：保持展开状态和当前焦点，不泄漏绑定或监听。
  view.update(Object.freeze({ ...sampleB2, revision: 'v8' }));
  assert.equal(panel.hidden, false);
  assert.equal(doc.activeElement, opt1);
  assert.equal(opt1.listenerCount('click'), 1);
  binder.setLocale('zh-Hant');
  assert.equal(doc.activeElement, opt1);
  assert.equal(opt1.queryByClass('mc-workspace-picker__option-label')[0].textContent, 'zh-Hant:isolated');

  // 更换草稿目标：关闭旧弹层并失效旧选项按钮。
  view.update(Object.freeze({ ...sampleB2, subject: 'draft-Y', revision: 'v1' }));
  assert.equal(panel.hidden, true);
  opt1.dispatchEvent({ type: 'click' });
  assert.equal(observed.length, 0);

  // busy 锁死全部交互。
  view.update(Object.freeze({ ...sampleB2, subject: 'draft-Y', revision: 'v2', busy: true }));
  assert.equal(trigger.disabled, true);
  assert.equal(panel.hidden, true);
  trigger.dispatchEvent({ type: 'click' });
  assert.equal(panel.hidden, true);

  // 重复选项 ID 不能激活；保留另一唯一可选项时只展示唯一选项。
  const dup = Object.freeze({ id: 'dup', type: 'new', label: L('isolated'), enabled: true });
  view.update(Object.freeze({
    ...sampleB2,
    subject: 'draft-Y',
    revision: 'v3',
    options: Object.freeze([
      Object.freeze({ id: 'opt0', type: 'local', label: L('local'), enabled: true }),
      Object.freeze({ id: 'opt1', type: 'new', label: L('isolated'), enabled: true }),
      dup,
      dup,
    ]),
  }));
  assert.equal(root.queryByClass('mc-workspace-picker__option').length, 2);

  // 无效版本不复用旧目标。
  view.update(Object.freeze({ ...sampleB2, version: 99 }));
  assert.equal(root.children[0].hidden, true);
  assert.equal(observed.length, 0);

  // 并存另一实例不受影响。
  const otherDom = createFakeDom();
  const otherBinder = createBinder();
  const otherView = create(otherDom.root, { bind: otherBinder.bind, emit: e => observed.push(e) });
  otherView.update(sampleB2);

  view.destroy();
  view.destroy();
  assert.equal(root.children.length, 0);
  assert.equal(binder.activeCount(), 0);
  view.update(sampleB2);
  assert.equal(root.children.length, 0);

  // 另一个实例仍正常工作。
  otherDom.root.queryByClass('mc-workspace-picker__option')[1].click();
  assert.deepEqual(observed.map(e => ({ ...e })), [{ kind: 'choose', subject: 'draft-X', revision: 'v7', id: 'opt1' }]);
  otherView.destroy();
  assert.equal(otherBinder.activeCount(), 0);
});
