const {test} = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

function fixture() {
  const scope = {};
  vm.runInNewContext(fs.readFileSync('web/project-tree.js','utf8'),scope);
  let reply;
  const tree = scope.CLATProjectTree.create({
    previewSessions: () => new Promise(resolve=>{ reply = sessions=>resolve({sessions}); }),
    render() {},
  });
  const saved = {root:'/saved', project_id:'one', route_id:null};
  const mounted = {...saved,route_id:'route'};
  return {tree,saved,mounted,resolve:rows=>reply(rows)};
}

test('mount by settings expands a previously unopened project without a sidebar click',()=>{
  const {tree,saved,mounted} = fixture();
  assert.equal(tree.state(saved).expanded,false);
  assert.equal(tree.state(mounted).expanded,true);
});

test('preview survives mount, but a late preview never replaces an authoritative empty list',async()=>{
  const {tree,saved,mounted,resolve} = fixture();
  const branch = tree.state(saved);
  Object.assign(branch,{opening:true,expanded:true,extraSessions:6});
  const read = tree.preview(saved,branch);
  resolve([{id:'recent'}]);
  await read;
  assert.equal(tree.state(mounted),branch);
  assert.equal(branch.preview[0].id,'recent');
  assert.equal(branch.extraSessions,6);
  const late = tree.preview(saved,branch);
  branch.items = [];
  resolve([{id:'stale'}]);
  await late;
  assert.equal(branch.preview[0].id,'recent');
  assert.equal(tree.state({...mounted,project_id:'other'}).preview,undefined);
});

test('sidebar busy indicator marks only the target session row and renders an absolute block spinner',()=>{
  const scope = {
    CLATI18n: { msg: k => k, bind() {}, attribute() {} },
  };
  vm.runInNewContext(fs.readFileSync('web/project-tree.js','utf8'),scope);
  const attrs = new Map();
  const group = {
    fresh: { disabled: false },
    group: { dataset: {}, classList: { toggle() {} } },
    toggle: {},
    title: {
      setAttribute(k, v) { attrs.set(k, v); },
      querySelector() { return {}; },
      append() {},
    },
    body: { hidden: false },
    badge: { remove() {} },
    list: {},
  };
  const tree = scope.CLATProjectTree.create({
    organization: { syncFolder() {} },
    render() {},
  });
  const row = { root: '/clat', project_id: 'p1', route_id: null, title: 'CLAT' };
  const ctx = { route: 'other' };

  // 点击具体会话时，只由会话行显示加载态，项目标题不重复转圈。
  tree.pending = { root: '/clat', session: 's1', token: 1 };
  tree.renderHeader(group, row, ctx, {});
  assert.equal(attrs.get('aria-busy'), 'false');

  // 新建会话或打开项目本身（无具体 session）时，项目标题显示加载态。
  tree.pending = { root: '/clat', session: null, token: 2 };
  tree.renderHeader(group, row, ctx, {});
  assert.equal(attrs.get('aria-busy'), 'true');

  // CSS 必须把 .session-item::after 显式设为 block + absolute，防止在 block 容器里塌成内联白括号。
  const css = fs.readFileSync('web/workbench.css', 'utf8');
  assert.match(
    css,
    /\.project-group\s+\.session-list\s+li\[aria-busy="true"\]\s*>\s*\.session-item::after\s*\{[^}]*position:\s*absolute[^}]*display:\s*block/s,
  );
});
