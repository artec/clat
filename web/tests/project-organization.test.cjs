const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

test('directory merge clears cached background activity when a settled row omits the list', () => {
  const source = fs.readFileSync(path.join(__dirname, '..', 'project-organization.js'), 'utf8');
  const scope = {
    window: { addEventListener() {} },
    CLATI18n: { bind() {}, msg: key => key },
  };
  vm.createContext(scope);
  vm.runInContext(source, scope);
  const organization = vm.runInContext(
    "CLATProjectOrganization.create({request:async()=>{},refresh:async()=>{},icon:()=>({})})",
    scope
  );
  organization.accept([
    { root: '/project', title: 'Project', background_activities: [{ session_id: 's', kind: 'terminal', count: 1 }] },
  ]);
  assert.equal(organization.rows()[0].background_activities.length, 1);
  // Settled rows omit the empty list entirely (serde skip_serializing_if and
  // older backends); the cached merge must treat a missing list as no live
  // activity instead of keeping the stale badge from the running phase.
  organization.accept([{ root: '/project', title: 'Project' }]);
  const merged = organization.rows()[0].background_activities;
  assert.ok(Array.isArray(merged), 'merged row must still carry the activity list');
  assert.equal(merged.length, 0);
});

test('Project name opens the project and toggles its branch independently of the folder', () => {
  let now = 1000;
  const element = () => {
    const clicks = [];
    return { dataset: {}, append() {}, setAttribute() {}, closest: () => null,
      addEventListener(type, fn) { if (type === 'click') clicks.push(fn); },
      click() { clicks.forEach(fn => fn()); } };
  };
  const scope = { Date: { now: () => now }, CLATI18n: { bind() {}, attribute() {} },
    document: { createElement: element, createElementNS: element } };
  vm.runInNewContext(fs.readFileSync(path.join(__dirname, '../project-tree.js'), 'utf8'), scope);
  const renders = [];
  const context = { route: 'other' };
  const opened = [], row = { root: '/a', route_id: 'a' };
  const tree = scope.CLATProjectTree.create({
    organization: { folderPin: element, menuButton: element, bind() {} },
    render() { renders.push(context.route); },
    async open(project) { opened.push(project); context.route = project.route_id; },
  });
  tree.views.set('a', {});
  const { title, toggle } = tree.createGroup(row, context);
  const branch = tree.state(row);
  branch.extraSessions = 6;
  title.click();
  assert.equal(branch.expanded, false);
  assert.equal(branch.extraSessions, 0);
  assert.deepEqual(renders, [], "do not redraw the outgoing project");
  now += 1000;
  title.click();
  assert.equal(branch.expanded, true);
  assert.deepEqual(renders, ['a']);
  toggle.click();
  assert.equal(branch.expanded, true);
  assert.deepEqual(opened, [row, row]);
});

test('First activation keeps cached sessions until the project list arrives, including an empty result', () => {
  const scope = { document: {}, CLATI18n: { bind() {}, attribute() {} } };
  vm.runInNewContext(fs.readFileSync(path.join(__dirname, '../project-tree.js'), 'utf8'), scope);
  const tree = scope.CLATProjectTree.create({ organization: { syncFolder() {} } });
  const row = { route_id: 'a', root: '/a' };
  const nav = { ready: false, sessionsLoaded: false, items: [], query: '' };
  tree.views.set('a', { view: { navigation: () => nav, summary: () => ({}) } });
  tree.state(row).items = [{ id: 'cached' }];
  tree.renderSession = (_, item) => item;
  tree.renderSessionIndicators = tree.renderSessionLimit = () => {};
  const list = () => ({ children: [], dataset: {}, contains() { return false; }, remove() {},
    replaceChildren(...items) { this.children = items; } });
  const snapshot = { list: list() };
  const group = { group: { dataset: {}, classList: { toggle() {} } }, body: { prepend() {} },
    toggle: { setAttribute() {} }, title: { setAttribute() {}, querySelector() {} },
    list: list(), more: {}, fresh: {}, badge: { remove() {} }, status: {}, retry: {} };
  const context = { route: 'a' };
  function render() {
    tree.renderHeader(group, row, context, snapshot);
    tree.renderChildren(group, row, context, nav);
    return group.list.children.map(item => item.id).join();
  }
  assert.equal(render(), 'cached');
  nav.ready = true;
  assert.equal(render(), 'cached');
  nav.sessionsLoaded = true;
  assert.equal(render(), '');
  assert.equal(group.list, snapshot.list);
});

test('Project preview builds only visible rows and keeps activity and search reachable', () => {
  const scope = { document: {}, CLATI18n: { bind() {}, attribute() {} } };
  vm.runInNewContext(fs.readFileSync(path.join(__dirname, '../project-tree.js'), 'utf8'), scope);
  const tree = scope.CLATProjectTree.create({ organization: { syncFolder() {} } });
  const row = { route_id: 'b', root: '/b', run_active: true, active_session_id: '99',
    background_activities: [{ session_id: '98', count: 1 }] };
  const branch = tree.state(row);
  branch.items = Array.from({ length: 100 }, (_, i) => ({ id: String(i) }));
  const nav = { query: '', archived: false };
  const group = { list: { dataset: {}, contains: () => false, replaceChildren(...rows) { this.children = rows; } },
    status: {}, retry: {}, more: {} };
  tree.renderSession = (_, session) => session.id;
  tree.renderSessionIndicators = () => {};
  tree.renderSessionLimit = () => {};
  const render = () => tree.renderChildren(group, row, { route: 'a' }, nav);
  render();
  assert.deepEqual(group.list.children, ['0','1','2','3','4','98','99']);
  assert.equal(group.more.hidden, false);
  branch.extraSessions = 6;
  render();
  assert.equal(group.list.children.length, 13);
  nav.query = '87';
  render();
  assert.deepEqual(group.list.children, ['87']);
  assert.equal(group.more.hidden, true);
});

test('folder clicks toggle the current project pin through the existing directory update', async () => {
  const calls = [];
  const scope = { window: { addEventListener() {} },
    document: { createElement: () => ({ dataset: {}, append() {}, setAttribute() {} }) },
    CLATI18n: { attribute() {} } };
  vm.runInNewContext(fs.readFileSync(path.join(__dirname, '../project-organization.js'), 'utf8'), scope);
  const row = { root: '/p', project_id: 'p', pinned: false };
  const org = scope.CLATProjectOrganization.create({
    icon() {}, async request(method, params) { calls.push([method, params]); },
    async refresh() { org.accept([{ ...row, pinned: calls.at(-1)[1].edit.pinned }]); },
  });
  org.accept([row]);
  const folder = org.folderPin(row, assert.fail);
  await folder.onclick();
  await folder.onclick();
  assert.deepEqual(JSON.parse(JSON.stringify(calls)), [
    ['workspace.update', { projectId: 'p', edit: { pinned: true } }],
    ['workspace.update', { projectId: 'p', edit: { pinned: false } }],
  ]);
});

test('project row defers pointer single-click and makes single-click and double-click mutually exclusive', async () => {
  let now = 1000;
  let nextTimerId = 1;
  const timers = new Map();
  let filesOpened = 0;
  const element = () => {
    const clicks = [];
    return {
      dataset: {},
      append() {},
      setAttribute() {},
      closest: () => null,
      addEventListener(type, fn) { if (type === 'click') clicks.push(fn); },
      click(event) { clicks.forEach(fn => fn(event)); },
    };
  };
  const scope = {
    Date: { now: () => now },
    setTimeout(fn, ms) {
      const id = nextTimerId++;
      timers.set(id, { fn, due: now + ms });
      return id;
    },
    clearTimeout(id) { timers.delete(id); },
    CLATI18n: { bind() {}, attribute() {} },
    document: {
      createElement: element,
      createElementNS: element,
      getElementById: (id) => id === 'files-open' ? { click() { filesOpened++; } } : null,
    },
  };
  const advance = (ms) => {
    now += ms;
    for (const [id, entry] of [...timers.entries()]) {
      if (entry.due <= now) {
        timers.delete(id);
        entry.fn();
      }
    }
  };
  vm.runInNewContext(fs.readFileSync(path.join(__dirname, '../project-tree.js'), 'utf8'), scope);
  const opened = [];
  const context = { route: 'a' };
  const rowA = { root: '/a', route_id: 'a' };
  const rowB = { root: '/b', route_id: 'b' };
  const host = {
    active: context,
    organization: { folderPin: element, menuButton: element, bind() {} },
    render() {},
    async open(project) {
      opened.push(project.route_id);
      context.route = project.route_id;
      return context;
    },
  };
  const tree = scope.CLATProjectTree.create(host);
  const groupA = tree.createGroup(rowA, context);
  const groupB = tree.createGroup(rowB, context);
  const branchA = tree.state(rowA);
  const branchB = tree.state(rowB);
  assert.equal(branchA.expanded, true);
  assert.equal(branchB.expanded, true);

  // 1. 双击当前活动项目 A：仅打开文件页，绝不收缩/展开列表。
  groupA.title.click({ detail: 1 });
  assert.equal(branchA.expanded, true, 'first click waits for double-click window');
  assert.equal(filesOpened, 0);
  now += 120;
  groupA.title.click({ detail: 2 });
  assert.equal(filesOpened, 1, 'double-click opens project files');
  assert.equal(branchA.expanded, true, 'double-click must not toggle expansion');
  advance(500);
  assert.equal(branchA.expanded, true, 'cancelled single-click must never fire later');
  assert.equal(opened.length, 0);

  // 2. 鼠标单击项目 A：等待双击窗口结束后仅触发一次收缩，不打开文件页。
  groupA.title.click({ detail: 1 });
  assert.equal(branchA.expanded, true);
  advance(260);
  assert.equal(branchA.expanded, false);
  assert.equal(filesOpened, 1);

  // 3. 双击非当前活动项目 B：先激活 B 再打开文件页，同样不切换 B 的展开态。
  context.route = 'a';
  opened.length = 0;
  groupB.title.click({ detail: 1 });
  now += 100;
  groupB.title.click({ detail: 2 });
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(opened, ['b']);
  assert.equal(branchB.expanded, true, 'double-clicking inactive project keeps its expansion unchanged');
  assert.equal(filesOpened, 2);
  advance(500);
  assert.equal(branchB.expanded, true);

  // 4. 快速依次单击两个不同项目 A -> B：A 的单击立即兑现不被吞掉，B 随后到期兑现。
  groupA.title.click({ detail: 1 });
  now += 80;
  groupB.title.click({ detail: 1 });
  assert.equal(branchA.expanded, true, 'clicking another project flushes previous project single-click');
  assert.equal(branchB.expanded, true);
  advance(260);
  assert.equal(branchB.expanded, false);
  assert.equal(filesOpened, 2);
});
