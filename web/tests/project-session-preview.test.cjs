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
