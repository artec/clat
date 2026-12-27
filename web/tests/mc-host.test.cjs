const {test} = require('node:test');
const assert = require('node:assert/strict');
const {readFileSync} = require('node:fs');
const vm = require('node:vm');
const {webcrypto} = require('node:crypto');
const source = readFileSync('web/mc-host.js','utf8');

function load(extra = {}) {
  const scope = {crypto:webcrypto,CLATI18n:{t:key=>key},...extra};
  vm.runInNewContext(source,scope);
  return scope;
}

test('a scoped view never silently redirects a session mutation to a project',()=>{
  const {mcPrefix} = load();
  for (const key of ['prompt.send','approval.respond','question.respond','input.submit','run.cancel','workbench.info',
    'session.new','session.switch','command.run','draft.open','permission.set','unknown.write']) {
    assert.equal(mcPrefix(key,'s','/workspace/a','/workspace/a/session/s'),'/workspace/a/session/s');
  }
  for (const key of ['session.routes','session.open','session.list','workspace.open','session.worktree','git.worktree.apply']) {
    assert.equal(mcPrefix(key,'s','/workspace/a','/workspace/a/session/s'),'/workspace/a');
  }
  assert.equal(mcPrefix('host.describe','s','/workspace/a','/workspace/a/session/s'),'');
});

test('changing the environment never creates a tree and cancelled preview cannot send',async()=>{
  const requests=[];
  const api=load({
    rpc:async (method,args)=>{requests.push(method); return {files:[],cwd:'tree',head:'head',boundary:'boundary'};},
    CLATDialog:{confirm:async()=>false},
  });
  const fresh=api.mcChoice('draft','local',null);
  assert.equal(fresh.options.find(v=>v.id==='fork').enabled,false);
  assert.deepEqual(requests,[]);
  assert.equal(await api.mcPreview({mode:'fork',session:'s'},'text',()=>true),null);
  assert.deepEqual(requests,['session.worktree_boundary','git.worktree.preview']);
});

test('first send retries the same operation and message after losing the receipt, never dispatches locally',async()=>{
  let picker,model,clears=0,connected=true;
  const requests=[],opened=[],stored=new Map();
  const node={hidden:true,append(){},after(){},addEventListener(){}};
  const api=load({
    sessionStorage:{getItem:k=>stored.get(k),setItem:(k,v)=>stored.set(k,v),removeItem:k=>stored.delete(k)},
    TextEncoder,composerDraftKey:'draft',
    document:{getElementById:()=>node},window:{addEventListener(){}},setTimeout(){},clearTimeout(){},
    el:()=>node,context:{isActive:()=>connected,navigationToken:()=>4,route:'default',openProject:row=>opened.push(row)},
    state:{sessions:[],sessionId:'s',composerGeneration:1},composerScope:'owner',composerOwns:()=>true,
    createMcWorkspacePicker:(_,options)=>{picker=options;return {update:value=>model=value};},
    composerSubmissionParams:(text,_,clientMessageId)=>({text,clientMessageId,summaryLocale:"zh-Hans"}),sessionSharesFor:()=>[],
    clearOwnedSubmittedText:()=>clears++,updateRunState(){},CLATDialog:{confirm:async()=>true},
    rpc:async (method,args)=>{
      requests.push([method,args]);
      switch(method){
        case 'session.routes':return {routes:[]};
        case 'git.worktree.list':return {trees:[]};
        case 'git.worktree.preview':return {files:[],cwd:'tree',head:'head',confirmation:'confirm'};
        case 'git.worktree.apply':return {cwd:'tree',operationId:args.operationId};
        case 'workspace.open':return {id:'dest'};
        case 'session.worktree':
          if (requests.filter(([m])=>m===method).length===1) throw Error('lost');
          return {admission:{receipt:{}},api_prefix:'/workspace/aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa/session/bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb'};
        default:throw Error('unexpected rpc');
      }
    },
  });
  vm.runInNewContext(readFileSync('web/mc-view-adapter.js','utf8'),api);
  const host=api.createMcHost();
  host.enable(['session-routes-v1','managed-worktrees-v1']);
  picker.emit({kind:'choose',subject:'owner',revision:model.revision,id:'new'});
  const input={owner:'owner',text:'hello',images:[],composerGeneration:1};
  await host.send(input);
  assert.equal(clears,0);
  assert.equal(opened.length,0);
  const resumed=api.createMcHost();
  resumed.enable(['session-routes-v1','managed-worktrees-v1']);
  assert.equal(resumed.selected('owner'),true);
  assert.equal([...stored.values()].some(v=>v.includes(input.text)),false);
  await resumed.send({...input,text:'different'});
  await resumed.send(input);
  assert.equal(stored.size,0);
  const calls=key=>requests.filter(([method])=>key===method).map(([,args])=>args);
  assert.equal(calls('prompt.send').length,0);
  assert.equal(calls('git.worktree.preview').length,1);
  assert.equal(calls('session.worktree').length,2);
  const delivered=structuredClone(calls('session.worktree'));
  assert.deepEqual(delivered[0],delivered[1]);
  assert.equal(calls('git.worktree.apply')[0].intent.clientMessageId,calls('session.worktree')[0].prompt.clientMessageId);
  assert.equal(clears,1);
  assert.equal(opened[0].route_id,'aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa/session/bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb');
});

test('localized attribute disposal only releases its own binding',()=>{
  const node={__clatBindings:new Map()};
  const {mcBind}=load({CLATI18n:{attribute:(n,k,compute)=>n.__clatBindings.set('@'+k,{compute})}});
  const first=mcBind(node,'aria-label','one'), second=mcBind(node,'aria-label','two');
  first();
  const entry=node.__clatBindings.get('@aria-label');
  assert.equal(entry.compute(),'two');
  second();
  assert.equal(entry.compute,null);
});

test('a stale navigation invalidates shared directory confirmation',async()=>{
  let sends=0,nav=2;
  const api=load({state:{selectionGeneration:1},authHeaders:()=>({}),workspacePrefix:'',projectPrefix:'',
    context:{navigationToken:()=>nav,isActive:()=>true},CLATDialog:{confirm:()=>++nav},
    CLATI18n:{error:()=>Error(),view:f=>f,t:k=>k},
    fetch:async()=>({json:()=>({ok:++sends>1,error:{message:'shared',presentation:{key:'session.shared_directory'}}})})});
  const app=readFileSync('web/app.js','utf8');
  vm.runInNewContext(app.slice(app.indexOf('async function rpc('),app.indexOf('function parseSseBlock')),api);
  await assert.rejects(api.rpc('input.submit',{}));
  assert.equal(sends,1);
});

const route='aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa';
const hostSource=readFileSync('web/project-host.js','utf8');
function hostHarness(handler) {
  const opened=[],views=new Map(),host={active:{route:'default',sessionRoute:route,parallelSessions:true}};
  const api=load({host,views,blocked:()=>false,hostRpc:handler,open:r=>opened.push(r.route_id),navigation:0});
  const take=(a,b)=>hostSource.slice(hostSource.indexOf(a),hostSource.indexOf(b,hostSource.indexOf(a)));
  vm.runInNewContext(take('function projectSummaries','function installHistoryShortcuts')+
    take('  const validWorkspace','  const currentRoute')+
    take('  function workspaceRow','  async function refresh('),api);
  return {api,opened};
}

test('handoff reuses foreground and attached sessions without nesting routes',async()=>{
  const requests=[];
  const {api,opened}=hostHarness(async(method,args,prefix)=>{
    requests.push(method);
    assert.equal(prefix,'/workspace/default');
    if (method==='session.routes') return {routes:[{session_id:'attached',route_id:route}]};
    if (method==='session.info') return {session_id:'main'};
    throw Error(method);
  });
  for (const id of ['attached','main']) await api.openConversation({route_id:'default/session/'+route},id,false,true);
  assert.deepEqual(opened,['default/session/'+route,'default']);
  assert.equal(requests.includes('session.open'),false);
});

test('open response after navigation cannot replace the current view',async()=>{
  const {api,opened}=hostHarness(async method=>{
    if(method==='session.routes') return {routes:[]};
    if(method==='session.info') return {};
    api.navigation++;
    return {route_id:route};
  });
  await api.openConversation({route_id:'default'},'new',false,true);
  assert.deepEqual(opened,[]);
});

test('main and child indicators coexist while the active child owns navigation',()=>{
  const {api}=hostHarness();
  const view=id=>({route:'default',view:{navigation:()=>id,summary:()=>({runningSession:id})}});
  const primary=view('main'),child={...view('child'),sessionRoute:route};
  const map=api.projectSummaries(new Map([['default',primary],[route,child]]),child,[]);
  const merged=map.get('default').view;
  assert.equal(merged.navigation(),'child');
  assert.deepEqual([...merged.summary().runningSessions],['main','child']);
  // 未落盘新会话的活跃运行仍须标记项目运行中，且不得向 runningSessions 塞入 undefined。
  const unnamed={route:'default',view:{summary:()=>({})}};
  const activity=new Map([['default',[{route_id:'r2',state:'running'}]]]);
  const summary=api.projectSummaries(new Map([['default',unnamed]]),unnamed,[],activity).get('default').view.summary();
  assert.equal(summary.running,true);
  assert.equal(summary.runningSessions.has(undefined),false);
});

test('only complete task routes are accepted and previews stay bounded',()=>{
  const {mcTaskRoute,mcFiles}=load({CLATI18n:{error:()=>Error(),t:(_,p)=>p?.count}});
  for(const prefix of ['/workspace/default','/workspace/a/session/b','/workspace/default/session/'+route+'/session/'+route]) {
    assert.throws(()=>mcTaskRoute(prefix));
  }
  assert.equal(mcTaskRoute('/workspace/default/session/'+route),'default/session/'+route);
  const files=mcFiles(Array.from({length:1300},(_,i)=>String(i)));
  assert.equal(files.length,21);
  assert.equal(files.at(-1),1300);
});

test('scoped views do not start terminal streams, drives or archive requests',async()=>{
  let calls=0;
  const scope=load({context:{sessionRoute:route},fetch:()=>calls++,WebSocket:()=>calls++,
    CLATI18n:{error:()=>Error('unavailable'),msg:k=>k}});
  for (const [path,name] of [['history-query','requestHistoryArchive'],['development/terminal','readTerminalOutput'],['development/terminal','openDesktopTerminalDrive']]) {
    const text=readFileSync('web/'+path+'.js','utf8');
    const start=text.lastIndexOf('\n',text.indexOf('function '+name+'('))+1;
    const end=text.slice(start).search(/\n(?:async )?function /);
    vm.runInNewContext(text.slice(start,end<0?undefined:start+end),scope);
  }
  await assert.rejects(scope.requestHistoryArchive('export',{}),/unavailable/);
  await scope.readTerminalOutput({},{});
  scope.openDesktopTerminalDrive({},{});
  assert.equal(calls,0);
});

test('reviewed cleanup explicitly disconnects idle routes before finish and stops on busy',async()=>{
  const calls=[];
  let busy=true;
  const api=load({context:{navigationToken:()=>1,isActive:()=>true},CLATDialog:{confirm:()=>true},
    rpc:async method=>{calls.push(method);return {workspaceId:'default',attached:[route]};},
    postWorkspace:async(prefix,method,args)=>{
      assert.equal(prefix,'/workspace/default');assert.equal(args.route_id,route);
      calls.push(method);if(busy)throw Error('busy');
    },openWorktreeDialog(){}});
  await assert.rejects(api.mcResult({},'cleanup'),/busy/);
  assert.deepEqual(calls,['git.worktree.review','session.release']);
  busy=false;
  await api.mcResult({},'cleanup');
  assert.deepEqual(calls.slice(-3),['git.worktree.review','session.release','git.worktree.finish']);
});

test('reverse handoff uses the chosen live conversation, never the reserved child',async()=>{
  const calls=[],opened=[];
  const api=load({state:{sessionId:'original'},context:{navigationToken:()=>1,isActive:()=>true,route:'default',
      openConversation:(...args)=>opened.push(args)},CLATDialog:{confirm:()=>true},
    rpc:async(method,args)=>{
      if(method==='workspace.open')return {id:route};
      calls.push(args.source);return {confirmation:'ok',session_id:'linked'};
    },postWorkspace:async()=>({sessions:[{id:'archived',archived:true},{id:'other'}]})});
  await api.mcHandoff({child:'reserved'},'local');
  assert.deepEqual(calls,['other','other']);
  assert.deepEqual(opened,[['linked',false,'default',true]]);
});

test('directory recovery requires a separate confirmation after boundary drift and never sends',async()=>{
  let model,emit,allow=false;
  const opened=[],requests=[];
  const node={append(){}};
  const api=load({el:()=>node,state:{},context:{navigationToken:()=>1,isActive:()=>true,openProject:r=>opened.push(r.route_id)},
    createMcReviewCard:(n,opts)=>{emit=opts.emit;return {update:m=>model=m,destroy(){}};},
    CLATDialog:{confirm:()=>allow},rpc:async(method,args)=>{
      requests.push(method);if(method==='workspace.open')return {id:route};
      assert.equal(args.prompt,undefined);throw {presentation:{key:'worktree.fork_invalid'}};
    }});
  vm.runInNewContext(readFileSync('web/mc-view-adapter.js','utf8'),api);
  api.mcReviewRow({connected:()=>true,fail:e=>{throw e;}},{task:{sourceSession:'from'}});
  const click=()=>emit({kind:'review',revision:model.revision,subject:model.subject,id:'directory'});
  await click();
  assert.deepEqual(opened,[]);
  allow=true;
  await click();
  assert.deepEqual(opened,[route]);
  assert.equal(requests.includes('prompt.send'),false);
});

test('one activity reader clears stale waiting indicators offline and reconciles on reconnect',async()=>{
  const {api}=hostHarness();
  const states=[];
  let poll,fail=false;
  const read=async()=>{
    if(fail) throw Error('offline');
    return {default:[{route_id:route,session_id:'s',state:'question'}]};
  };
  api.watchSessionActivity(read,rows=>states.push(rows.get('default')[0].state),fn=>poll=fn);
  await new Promise(resolve=>setImmediate(resolve));
  await poll();
  fail=true;
  await poll();
  fail=false;
  await poll();
  assert.deepEqual(states,['question','offline','question']);
});

test('new session under a running or shared project uses the normal project action and preserves default selection',async()=>{
  for(const primary of [{primary_running:true},{primary_subscribers:2}]) {
    const {api,opened}=hostHarness(async(method,args)=>{
      if(method==='session.routes') return {...primary,routes:[]};
      assert.equal(method,'session.open');
      assert.equal(args.fresh,true);
      return {route_id:route};
    });
    api.host.active.sessionRoute=null;
    api.views.set('default',{view:{summary:()=>({running:false}),navigation:()=>({selected:'main'})}});
    await api.openConversation({route_id:'default'},null,true);
    assert.deepEqual(opened,['default/session/'+route]);
  }
});

test('a task without live history does not offer a reverse handoff or mount a project',async()=>{
  let reads=0;
  const api=load({state:{mcHandoff:true},context:{isActive:()=>true},
    el:()=>({children:[],append(n){this.children.push(n);},addEventListener(){}}),
    createMcReviewCard:()=>({update(){},destroy(){}}),
    postWorkspace:async(prefix,method)=>{
      assert.equal(method,'session.list');
      assert.equal(prefix,'/workspace/'+route);
      return {sessions:[{id:'other',archived:++reads===1}]};
    }});
  for (const [workspaceId,count] of [[undefined,0],[route,0],[route,1]]) {
    const node=api.mcReviewRow({connected:()=>true},{workspaceId,task:{}});
    await new Promise(resolve=>setImmediate(resolve));
    assert.equal(node.children.length,count);
  }
  assert.equal(reads,2);
});

test('discarding a pending worktree request retains the composer and never sends',async()=>{
  const saved={mode:'fork',session:'s',saved:{args:{intent:{action:'managed'}}}};
  let reset,deleted,cleared=false;
  const prepended=[],appended=[];
  const trigger={prepend:n=>prepended.push(n),querySelector:()=>prepended[0]||null};
  const seat={dataset:{},querySelector:()=>trigger,after:n=>reset=n,append(){},addEventListener(){}};
  const api=load({
    state:{sessionId:'s'},composerDraftKey:'owner',composerScope:'s',context:{isActive:()=>true},
    document:{getElementById:()=>seat},
    window:{addEventListener(){}},clearTimeout(){},setTimeout(){},
    svgIcon:name=>({name,classes:[],classList:{add(c){this.list.push(c);},list:[]}}),
    el:(_,cls)=>({className:cls,append:n=>appended.push(n),addEventListener(_,fn){this.click=fn;}}),createMcWorkspacePicker:()=>({update(){}}),
    sessionStorage:{getItem:()=>deleted?null:JSON.stringify(saved),removeItem:k=>deleted=k},
    clearOwnedSubmittedText:()=>cleared=true,
    rpc:async method=>{assert.ok(['session.routes','git.worktree.list'].includes(method));return {routes:[]};},
  });
  const host=api.createMcHost();
  host.enable(['session-routes-v1','managed-worktrees-v1']);
  assert.equal(seat.dataset.mode,'fork');
  assert.equal(reset.className,'context-pill mc-reset-attempt');
  assert.equal(prepended.length,1);
  assert.equal(prepended[0].name,'branch');
  assert.equal(appended.length,1);
  assert.equal(appended[0].name,'return');
  assert.equal(reset.hidden,false);
  assert.equal(seat.hidden,false);
  await reset.click();
  assert.equal(deleted,'clat.worktree.attempt.v1.owner');
  assert.equal(cleared,false);
  assert.equal(host.selected('s'),false);
  assert.equal(seat.dataset.mode,'local');
  assert.equal(prepended.length,1);
  assert.equal(reset.hidden,true);
  assert.equal(seat.hidden,true);
});

test('worktree picker stays hidden in ordinary main sessions and shows only inside worktree sessions or active requests',async()=>{
  const mount = async (result, {fail = false, saved = null, panelOpen = false} = {}) => {
    const dispatched = [];
    const panel = {hidden: !panelOpen, dataset:{}};
    const container = {dispatchEvent: evt => { dispatched.push(evt); panel.hidden = true; }};
    const trigger = {prepend(){}, querySelector:()=>null};
    const seat = {
      hidden: true,
      dataset: {},
      querySelector: sel => sel === '.mc-workspace-picker__panel' ? panel
        : sel === '.mc-workspace-picker' ? container : trigger,
      after(){}, append(){}, addEventListener(){},
    };
    const api = load({
      state:{sessionId:'s'}, composerDraftKey:'owner', composerScope:'s',
      context:{isActive:()=>true},
      document:{body:{}, getElementById:()=>seat},
      window:{addEventListener(){}},
      el:(_,cls)=>({className:cls,append(){},addEventListener(){}}),
      createMcWorkspacePicker:()=>({update(){}}),
      sessionStorage:{getItem:()=>saved ? JSON.stringify(saved) : null, removeItem(){}},
      FocusEvent:class{constructor(type,init){this.type=type;this.relatedTarget=init?.relatedTarget;}},
      rpc:async method => {
        if (method !== 'git.worktree.list') return {routes:[]};
        if (fail) throw Error('not git');
        return result;
      },
    });
    const host = api.createMcHost();
    host.enable(['session-routes-v1','managed-worktrees-v1']);
    await new Promise(resolve => setImmediate(resolve));
    await new Promise(resolve => setImmediate(resolve));
    return {seat, panel, dispatched, api};
  };

  // 普通主仓库会话：保持隐藏。
  const main = await mount({trees:[{path:'/repo',main:true,current:true,managed:false}]});
  assert.equal(main.seat.hidden,true);

  // 空列表或非 Git 错误：保持隐藏。
  const empty = await mount({trees:[]});
  assert.equal(empty.seat.hidden,true);
  const failed = await mount(null,{fail:true});
  assert.equal(failed.seat.hidden,true);

  // 非主/托管工作树会话：显示触发器。
  const linked = await mount({trees:[
    {path:'/repo',main:true,current:false,managed:false},
    {path:'/repo-wt',main:false,current:true,managed:false},
  ]});
  assert.equal(linked.seat.hidden,false);

  const managed = await mount({trees:[{path:'/repo-wt',main:true,current:true,managed:true}]});
  assert.equal(managed.seat.hidden,false);

  // 普通主仓库但存在待重试工作树请求：必须显示以便查看/重置。
  const pending = await mount(
    {trees:[{path:'/repo',main:true,current:true}]},
    {saved:{mode:'new',session:'s',saved:{args:{intent:{action:'managed'}}}}},
  );
  assert.equal(pending.seat.hidden,false);

  // 从工作树态或打开态收起时同步关闭浮层。
  const closing = await mount({trees:[{path:'/repo',main:true,current:true}]}, {panelOpen:true});
  assert.equal(closing.seat.hidden,true);
  assert.equal(closing.panel.hidden,true);
  assert.equal(closing.dispatched.at(-1)?.type,'focusout');
});

test('workspace picker popup dismisses on outside click and Escape, aligns to composer shell, and attaches option icons',()=>{
  const docListeners=new Map(), winListeners=new Map(), dispatched=[];
  let positioned=0, closedSibling=0;
  const panel={hidden:false,dataset:{},children:[],contains:n=>n===panel,setAttribute(k,v){this.attrs??={};this.attrs[k]=v;},querySelectorAll:()=>options};
  const trigger={contains:n=>n===trigger};
  const container={dispatchEvent(evt){dispatched.push(evt);panel.hidden=true;}};
  const options=['local','new','carry','fork'].map(()=>({icons:[],prepend(n){this.icons.push(n);},querySelector(){return this.icons[0]||null;}}));
  const seat={
    contains:n=>n===seat||n===trigger||n===panel,
    querySelector:sel=>sel==='.mc-workspace-picker'?container:sel==='.mc-workspace-picker__trigger'?trigger:panel,
  };
  const body={};
  const api=load({
    context:{isActive:()=>true},
    document:{body,addEventListener:(t,fn)=>docListeners.set(t,fn)},
    window:{addEventListener:(t,fn)=>winListeners.set(t,fn)},
    CLATI18n:{t:k=>k,attribute:(n,k,fn)=>n.setAttribute(k,fn())},
    svgIcon:name=>({name,classList:{add(c){this.c=c;}}}),
    positionUsagePopover:(_,__,align)=>{assert.equal(align,'left');positioned++;},
    activeComposerPopup:{close(){closedSibling++;}},
    FocusEvent:class{constructor(type,init){this.type=type;this.relatedTarget=init?.relatedTarget;}},
    KeyboardEvent:class{constructor(type,init){this.type=type;this.key=init?.key;this.bubbles=init?.bubbles;}},
  });
  api.mcInstallPickerPopup(seat);
  assert.equal(positioned,1);
  assert.equal(closedSibling,1);
  assert.equal(panel.attrs['data-heading'],'mc.environment');
  assert.deepEqual(options.map(o=>o.icons[0].name),['folder','branch','copy','history']);
  // 点击面板或触发器内部不关闭。
  docListeners.get('pointerdown')({target:panel});
  assert.equal(panel.hidden,false);
  // 点击空白处立即关闭且不抢焦点。
  docListeners.get('pointerdown')({target:{}});
  assert.equal(panel.hidden,true);
  assert.equal(dispatched.at(-1).type,'focusout');
  assert.equal(dispatched.at(-1).relatedTarget,body);
  // Escape 键关闭并交由组件恢复焦点。
  panel.hidden=false;
  docListeners.get('keydown')({key:'Escape',preventDefault(){},stopPropagation(){}});
  assert.equal(panel.hidden,true);
  assert.equal(dispatched.at(-1).type,'keydown');
  assert.equal(dispatched.at(-1).key,'Escape');
});

test('a refused fresh text submission can move once, with no prompt or local retry on a lost receipt',async()=>{
  const calls=[],opened=[];
  let enabled=true,clears=0,confirmations=0;
  const node={append(){},after(){},addEventListener(){}};
  const api=load({
    document:{getElementById:()=>node},window:{addEventListener(){}},setTimeout(){},clearTimeout(){},
    el:()=>node,context:{isActive:()=>true,navigationToken:()=>4,route:'default',sessionRoute:'child',openProject:row=>opened.push(row)},
    state:{sessions:[],sessionId:null,composerGeneration:1,selectionGeneration:7},composerScope:'owner',composerOwns:()=>true,
    createMcWorkspacePicker:()=>({update(){}}),requireBuiltin(){},authHeaders:()=>({}),
    projectPrefix:'/workspace/default',workspacePrefix:'/workspace/default/session/child',
    composerSubmissionParams:(text,_,clientMessageId)=>({text,clientMessageId}),sessionSharesFor:()=>[],
    clearOwnedSubmittedText:()=>clears++,updateRunState(){},CLATDialog:{confirm:async()=>{confirmations++;return false;}},
    CLATI18n:{msg:k=>k,error:()=>Error(),view:f=>f,t:k=>k},
    fetch:async(path,options)=>{
      const method=path.split('/api/')[1], args=JSON.parse(options.body);
      calls.push({method,args,path});
      const ok=value=>({json:async()=>({ok:true,value})});
      switch(method){
        case 'input.submit':return {json:async()=>({ok:false,error:{code:'busy',presentation:{key:'session.shared_directory'}}})};
        case 'session.routes':return ok({routes:[]});
        case 'git.worktree.list':return ok({trees:[]});
        case 'git.worktree.auto.policy':return ok({enabled});
        case 'git.worktree.auto.create':return ok({operationId:args.operationId});
        case 'session.worktree':
          if (calls.filter(c=>c.method===method).length===1) throw Error('lost');
          return ok({admission:{},api_prefix:'/workspace/aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa/session/bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb'});
        default: throw Error(method);
      }
    },
  });
  const app=readFileSync('web/app.js','utf8');
  vm.runInNewContext(app.slice(app.indexOf('async function rpc('),app.indexOf('function parseSseBlock')),api);
  api.mcHost=api.createMcHost();
  api.mcHost.enable(['session-routes-v1','managed-worktrees-v1','automatic-worktrees-v1']);
  const input={owner:'owner',text:'hello',images:[],composerGeneration:1};
  const submit=()=>api.rpc('input.submit',{text:'hello',clientMessageId:'same'},{copy:input});
  assert.equal((await submit()).copyHandled,true);
  assert.equal(clears,0);
  assert.equal(confirmations,0);
  await api.mcHost.send(input);
  const creates=calls.filter(c=>c.method==='git.worktree.auto.create');
  assert.equal(creates.length,2);
  assert.equal(creates[0].args.routeId,'child');
  assert.equal(creates[0].args.selection,7);
  assert.equal(creates[0].args.clientMessageId,'same');
  assert.deepEqual(creates[0],creates[1]);
  assert.equal(calls.filter(c=>c.method==='input.submit').length,1);
  assert.equal(clears,1);
  assert.equal(opened.length,1);
  enabled=false;
  await assert.rejects(submit());
  enabled=true;
  api.state.sessionId='existing';
  await assert.rejects(submit());
  api.state.sessionId=null;
  assert.equal(await api.mcHost.isolate(input,{references:[{}]},()=>true),false);
  assert.equal(await api.mcHost.isolate({...input,images:[{}]}, {},()=>true),false);
  assert.equal(confirmations,2);
  assert.equal(calls.filter(c=>c.method==='git.worktree.auto.create').length,2);
});

test('copy settings use server state, preserve retention when disabled and roll back stale saves',async()=>{
  const fields=[],writes=[];
  const api=load({
    el:()=>({addEventListener(_,fn){this.change=fn;},checkValidity:()=>true}),
    settingsControlRow:(_,input)=>input,CLATI18n:{bind(){}},
    rpc:async(method,args)=>{
      writes.push(args);
      if(writes.length===2)throw Error('stale');
      return {enabled:args.enabled,keep:args.keep,cleanup:args.cleanup};
    },
  });
  const page=readFileSync('web/settings-pages.js','utf8');
  vm.runInNewContext(page.slice(page.indexOf('const copyLabel =')),api);
  const error={hidden:true};
  api.bindCopyPolicy({append:input=>fields.push(input)},{enabled:false,cleanup:true,keep:15},()=>true,error);
  const [enabled,clean,keep]=fields;
  assert.ok(clean.disabled && keep.disabled);
  enabled.checked=true;
  await enabled.change();
  assert.equal(keep.disabled,false);
  clean.checked=false;
  await clean.change();
  assert.equal(writes[1].expected.enabled,true);
  assert.equal(error.hidden,false);
  assert.equal(clean.checked,true);
  await clean.change();
  assert.equal(writes.length,2);
  clean.checked=false;
  await clean.change();
  assert.equal(keep.disabled,true);
  assert.equal(keep.value,15);
});

test('ordinary session list returns from a child to the running main session without opening a second owner',async()=>{
  const {api,opened}=hostHarness(async method=>{
    if(method==='session.routes') return {routes:[]};
    if(method==='session.info') return {session_id:'main'};
    throw Error('unexpected '+method);
  });
  api.views.set('default',{view:{summary:()=>({running:true}),navigation:()=>({selected:'main'})}});
  await api.openConversation({route_id:'default'},'main',false);
  assert.deepEqual(opened,['default']);
});

test('ordinary session list scopes waiting and running indicators by project and clears settled work',()=>{
  const {api}=hostHarness();
  const view=route=>({route,view:{navigation:()=>({}),summary:()=>({})}});
  const a=view('default'),b=view(route),views=new Map([['default',a],[route,b]]);
  const activity=new Map([['default',[{session_id:'same',state:'approval'}]],[route,[{session_id:'same',state:'question'}]]]);
  const summary=id=>api.projectSummaries(views,a,[],activity).get(id).view.summary();
  assert.equal(summary('default').sessionStates?.get('same'),'approval');
  assert.equal(summary(route).sessionStates?.get('same'),'question');
  activity.set(route,[]);
  assert.equal(summary(route).runningSessions.has('same'),false);
  assert.equal(summary('default').runningSessions.has('same'),true);
});

test('retirement drops only inactive views confirmed missing from a successful workspace snapshot',()=>{
  const {api}=hostHarness();
  const disposed=[];
  const child=(route,id)=>({route,viewKey:route+'/session/'+id,sessionRoute:id,
    view:{navigation:()=>({selected:'history-'+id})},dispose:()=>disposed.push(id)});
  const a=child('default','a'),b=child('default','b'),c=child('another','c');
  const views=new Map([a,b,c].map(v=>[v.viewKey,v]));
  const remembered=new Map();
  api.retireSessionViews(views,b,'default',[{state:'offline'}],remembered);
  assert.equal(views.size,3);
  api.retireSessionViews(views,b,'default',[],remembered);
  assert.deepEqual(disposed,['a']);
  assert.equal(remembered.get(a.viewKey).session,'history-a');
  assert.deepEqual([...views.values()],[b,c]);
});

test('the breadcrumb uses the matching live list preview until a title is available',()=>{
  const state={sessionId:'second',workbench:{session:{id:'second'}},
    sessions:[{id:'first',title:'unrelated'},{id:'second',title:'preview'}]};
  const scope={state,CLATI18n:{msg:k=>k},document:{getElementById(){}},dom:{}};
  vm.runInNewContext(readFileSync('web/view-context.js','utf8'),scope);
  const label=()=>scope.activeViewContext({}).crumbs().at(-1).label();
  assert.equal(label(),'preview');
  state.workbench.session.title='renamed';
  assert.equal(label(),'renamed');
  state.sessionId='first';
  assert.equal(label(),'unrelated');
});

test('retired session unsubscribes from browser history, language changes and intervals',()=>{
  const timers=new Set(),listeners=new Set(),history={state:{},replaceState(){},pushState(){}};
  const window={addEventListener(){},getComputedStyle(){},setTimeout, setInterval:fn=>timers.add(fn)&&fn,clearInterval:id=>timers.delete(id)};
  const document={createElement(){},createElementNS(){},createTextNode(){},createDocumentFragment(){}};
  const api={EventTarget,window,document,history,location:{href:'file:///workspace/'},URL,
    CLATI18n:{onChange:fn=>{listeners.add(fn);return ()=>listeners.delete(fn);},locale:'en'}};
  const start=hostSource.indexOf('  function createApplicationHistory()');
  vm.runInNewContext(hostSource.slice(start,hostSource.indexOf('  function projectUrl',start)),api);
  vm.runInNewContext(readFileSync('web/project-context.js','utf8'),api);
  const host={history:api.createApplicationHistory()};
  const ctx=api.CLATProjectContext.create({},'default',host);
  let calls=0;
  ctx.history.subscribe(()=>calls++);
  ctx.CLATI18n.onChange(()=>calls++);
  ctx.setInterval(()=>calls++,2000);
  api.CLATI18n.locale='zh-Hans';
  assert.equal(ctx.CLATI18n.locale,'zh-Hans');
  host.history.push('/one');
  assert.equal(calls,1);
  ctx.dispose();
  host.history.push('/two');
  assert.equal(calls,1);
  assert.equal(timers.size+listeners.size,0);
});

test('reloading an attached session keeps a valid Host query and conversation selection',()=>{
  const location={href:'file:///workspace/'};
  const api={location,URL,URLSearchParams,host:{}};
  const section=(a,b)=>hostSource.slice(hostSource.indexOf(a),hostSource.indexOf(b,hostSource.indexOf(a)));
  vm.runInNewContext(section('  const currentRoute','  const message')+
    section('  function projectUrl','  function retainActiveRoute')+';this.readRoute=currentRoute;',api);
  const navigate=key=>{
    const target=new URL(api.projectUrl(key,'#/workbench'),location.href);
    assert.equal(target.search.includes('%'),false);
    Object.assign(location,{href:target.href,search:target.search});
    assert.equal(api.readRoute(),key);
  };
  for (const project of ['default',route]) {
    navigate(project+'/session/'+route);
    navigate(project);
  }
});

test('selecting a saved conversation returns to chat even when the previous page was settings',async()=>{
  const {api}=hostHarness(async()=>({routes:[{session_id:'child',route_id:route}]}));
  api.views.set('default',{view:{summary:()=>({}),navigation:()=>({selected:'main'})}});
  const pages=[];
  api.open=(_row,options)=>pages.push(options.hash);
  for(const id of ['main','child']) await api.openConversation({route_id:'default'},id,false);
  assert.deepEqual(pages,['#/workbench','#/workbench']);
});
