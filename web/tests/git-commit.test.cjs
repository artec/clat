const {test}=require('node:test');
const assert=require('node:assert/strict');
const fs=require('node:fs');
const vm=require('node:vm');

function element(tag, cls){
  const node={tag,className:cls||'',children:[],dataset:{},style:{},hidden:false,disabled:false,value:'',type:'',
    append(...items){for(const item of items)item.parent=this;this.children.push(...items);},
    replaceChildren(...items){this.children=items;},
    setAttribute(name,value){this[name]=value;},
    remove(){this.removed=true;if(this.parent)this.parent.children=this.parent.children.filter(child=>child!==this);},
    after(child){child.parent=this.parent;const at=this.parent.children.indexOf(this);this.parent.children.splice(at+1,0,child);},
    querySelector(selector){return this.querySelectorAll(selector)[0]||null;},
    querySelectorAll(selector){
      const want=selector.startsWith('.')?selector.slice(1):null;
      const match=node=>{
        const className=node.className||'';
        const hit=(!want||className===want||className.split(' ').includes(want))&&(!selector.startsWith('button')||node.tag==='button');
        return (hit?[node]:[]).concat((node.children||[]).flatMap(match));
      };
      return (this.children||[]).flatMap(match);
    }};
  return node;
}

function graphScope(){
  const shown=[];
  const scope={shown,document:{createElementNS:()=>element('svg'),createTextNode:text=>({text})},
    localStorage:{getItem:()=>null},
    el:(tag,cls)=>element(tag,cls),
    CLATI18n:{attribute(){},bind(){}},
    devButton(key){const node=element('button','dev-button');node.dataset.key=key;return node;},
    devText:key=>key,
    gitFileRow:file=>({file}),
    svgIcon(){return element('svg');}};
  vm.createContext(scope);
  vm.runInContext(fs.readFileSync('web/development/git-graph.js','utf8'),scope);
  return scope;
}

test('commit text keeps the message plain and colors only the patch',()=>{
  const {gitCommitParts}=graphScope();
  const sample=[
    'commit 09ae21227a890d538378e9b609f81e6a9cdfd2de',
    'Author: dengcb <deng@artec.com>',
    '',
    '    chore: bump workspace',
    '    diff --git a/not-a-patch b/not-a-patch',
    'diff --git a/Cargo.toml b/Cargo.toml',
    'index 2299fd0..2954534 100644',
    '--- a/Cargo.toml',
    '+++ b/Cargo.toml',
    '@@ -10,7 +10,7 @@ checksum = "3201"',
    '-version = "0.3.3"',
    '+version = "0.3.4"',
    ' name = "atlink-core"',
    '\\ No newline at end of file',
  ].join('\n');
  assert.deepEqual(JSON.parse(JSON.stringify(gitCommitParts(sample).map(part=>part.kind))),[
    'commit','meta','message','message','message','file','meta','old','new','hunk','del','add','context','note',
  ]);
});

test('choosing a commit opens its details and a later graph reload leaves that request alone',async()=>{
  const scope=graphScope();
  const host=element('section');
  const row={id:'abc',parents:['def'],subject:'chore',refs:[],author:'dengcb',date:'Sun'};
  const graph=scope.createGitGraph(host,{
    call:async method=>{
      if(method==='git.history')return {commits:[row],nextCursor:null};
      if(method==='git.commit.files')return {files:[],parent:'def'};
      throw new Error(method);
    },
    open(){},current:()=>true,report(error){throw error;},showCommit:item=>scope.shown.push(item.id),state:{},
  });
  await graph.load();
  const button=host.querySelector('button');
  button.onclick();
  await new Promise(resolve=>setImmediate(resolve));
  assert.deepEqual(scope.shown,['abc']);
  assert.equal(host.querySelectorAll('button').some(button=>button.dataset.key==='commit_details'),false);
  await graph.load();
  await new Promise(resolve=>setImmediate(resolve));
  assert.deepEqual(scope.shown,['abc']);
});

function tabScope(){
  const replaced=[];
  const scope={
    replaced,
    el:()=>element('div'),
    CLATI18n:{attribute(){},bind(){}},
    navigationIcon:()=>({classList:{add(){}}}),
    navigationOverview:()=>({append(){}}),
    pageText:key=>key,
    devText:key=>key,
    pageEmpty:()=>element('p'),
    devEditorPhrases:()=>({}),
    devId:()=>'1',
    developmentFileIcon:()=>element('svg'),
    requestAnimationFrame(){},
    globalThis:{CLATDevelopmentWidgets:{diff:()=>({destroy(){},position:()=>null,setMode(){},navigate(){},setPhrases(){},restore(){}})}},
  };
  vm.createContext(scope);
  vm.runInContext(fs.readFileSync('web/development/git-tabs.js','utf8'),scope);
  return scope;
}

test('an open commit detail survives the graph refresh that would otherwise restore the overview',()=>{
  const scope=tabScope();
  const seatState={tab:null,graph:{detail:'abc'},tabs:new Map(),snapshot:{files:[],branch:'main'}};
  const ui={tabs:{replaceChildren(){}},toolbar:{replaceChildren(){},append(){}},mount:{replaceChildren(){scope.replaced.push('mount');},querySelector:()=>({append(){}})},page:{dataset:{},dispatchEvent(){}},repoName:{textContent:'atlink'}};
  const tabs=scope.createGitTabs(ui,{seat:()=>seatState,call(){},openFile(){},report(){}});
  tabs.refresh();
  return tabs.reload().then(()=>{
    assert.deepEqual(scope.replaced,[]);
    assert.equal(seatState.graph.detail,'abc');
    seatState.graph.detail=null;
    tabs.refresh();
    assert.deepEqual(scope.replaced,['mount']);
    assert.equal(seatState.graph.detail,null);
    seatState.graph.detail='abc';
    ui.mount.querySelector=()=>({dataset:{commit:'other'},append(){}});
    tabs.refresh();
    assert.equal(seatState.graph.detail,null);
  });
});
