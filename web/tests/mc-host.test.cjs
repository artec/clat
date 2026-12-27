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
  const unnamed={...child,parallelRows:[{route_id:'r2',active_run:{prompt_rpc_id:'p1'}}]};
  const summary=api.projectSummaries(new Map([['default',unnamed]]),unnamed,[]).get('default').view.summary();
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

test('active route polling marks previous rows offline after transport failure',async()=>{
  let poll,fail=false;
  const states=[];
  const node=()=>({append(){},after(){},addEventListener(){},setAttribute(){}});
  const api=load({state:{sessions:[]},el:node,context:{isActive:()=>true},window:node(),document:{getElementById:node},
    setTimeout:fn=>{poll=fn;},clearTimeout(){},CLATI18n:{bind(){},t:k=>k},
    createMcSessionStatus:()=>({update:r=>states.push(r.state),destroy(){}}),
    rpc:async()=>{if(fail)throw Error('offline');return {routes:[{route_id:route,active_run:null}]};}});
  vm.runInNewContext(readFileSync('web/mc-view-adapter.js','utf8'),api);
  api.createMcHost().enable(['session-routes-v1']);
  await new Promise(resolve=>setImmediate(resolve));
  fail=true;
  await poll();
  assert.deepEqual(states,['idle','offline']);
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
  await reset.click();
  assert.equal(deleted,'clat.worktree.attempt.v1.owner');
  assert.equal(cleared,false);
  assert.equal(host.selected('s'),false);
  assert.equal(seat.dataset.mode,'local');
  assert.equal(prepended.length,1);
  assert.equal(reset.hidden,true);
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
