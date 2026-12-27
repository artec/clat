/* Project-owned PTYs; page lifecycle only attaches/detaches presentation. */
function installDevelopmentTerminal(){
  let projects=[],selected=null,active=false,epoch=0,refreshEpoch=0,preferredShell='',menuClose=null,creating=false,renderStamp='',directoryError=null;
  const terminals=new Map(),expanded=new Map();
  const actions={render,refresh:()=>void refresh(),canCreate:()=>devAvailable()&&!creating,hasSelection:()=>Boolean(selected),create:project=>void createTerminal('',project),select:(project,row)=>void choose(project,row),claim:()=>void claim(true),find:async()=>{const text=await CLATDialog.prompt(devText('find_terminal'));if(text)selected?.widget.search.findNext(text);},copy:()=>void navigator.clipboard.writeText(selected?.widget.term.getSelection()||'').catch(report),clear:()=>selected?.widget.term.clear(),menu:rowMenu,cleanup:project=>void cleanup(project),shellMenu:source=>void shellMenu(source)};
  const ui=createTerminalPage(actions),{node,mount,notice}=ui;document.body.append(node);
  const trigger=devButton('terminal',()=>presentPage(node));trigger.id='terminal-open';trigger.hidden=true;document.body.append(trigger);
  const visible=()=>active&&context.isActive()&&devAvailable(),report=error=>notice.report(error);
  const currentProject=()=>projects.find(project=>project.route_id===context.route)||{root:state.workbench?.project?.root,title:state.workbench?.project?.root,route_id:context.route,terminals:[]};
  function render(){const stamp=JSON.stringify([projects,selected?.id,ui.query.value,[...expanded],creating]);if(stamp!==renderStamp){const top=ui.list.scrollTop;renderTerminalDirectory(ui,projects,selected,actions,expanded);ui.list.scrollTop=top;renderStamp=stamp;}ui.empty.hidden=Boolean(selected)||creating;ui.name.textContent=terminalHeading(selected?.row);registerView(node,{crumbs:()=>[{label:()=>devText('terminal'),run:()=>{delete node.dataset.detail;}},...(selected?[{label:()=>projectDisplayName(currentProject().root,currentProject().title)},{label:()=>terminalHeading(selected.row)}]:[])]});}
  async function refresh(){
    if(!devAvailable()){notice.unavailable();return;}
    const request=++refreshEpoch,previous=currentProject().terminals,previousIndex=previous.findIndex(row=>row.id===selected?.id);
    try{const data=await rpc('terminal.directory',{});if(request!==refreshEpoch)return;projects=data.projects;
      const local=currentProject();for(const [id,seat]of terminals){const row=local.terminals.find(row=>row.id===id);if(!row){dispose(seat);if(selected===seat){selected=null;notice.reset();delete node.dataset.detail;}terminals.delete(id);}else seat.row=row;}
      render();notice.clear(directoryError);directoryError=null;
      if(!selected&&visible()&&!creating){const row=local.terminals[Math.min(Math.max(previousIndex,0),local.terminals.length-1)];if(row)await select(row);else{const other=projects.find(p=>p.terminals.length);if(other)await choose(other,other.terminals.at(-1));}}
    }catch(error){if(request===refreshEpoch){directoryError=error;report(error);}}
  }
  function dispose(seat){seat.disposed=true;seat.stream?.abort();seat.drive?.close();seat.unsubscribe?.();seat.widget.destroy();seat.element.remove();}
  function makeSeat(id,row){const element=el('div','dev-terminal-screen');mount.append(element);const widget=globalThis.CLATDevelopmentWidgets.terminal(element,{...devTerminalOptions(),disableStdin:true});swallowHostAnsweredQueries(widget.term);calmTerminalIme(widget.term);const seat={id,root:currentProject().root,row,element,widget,offset:0,sequence:0,lease:0,controlled:false,pendingInput:'',inputLane:Promise.resolve(),sizeLane:Promise.resolve(),sizeVersion:0};wireTerminalSeat(seat,{report,fit,notice,isVisible:()=>selected===seat&&visible()});return seat;}
  async function choose(project,row){
    if(project.root!==currentProject().root){const target=await context.openProject(project,{hash:'#/terminal'});if(target)await target.view.openTerminal(row.id);return;}
    await select(row,true);
  }
  async function select(row,focus=false){
    if(!devAvailable()){notice.unavailable();return;}
    const request=++epoch;await devLoadTerminalFonts();if(request!==epoch)return;
    selected?.stream?.abort();selected?.drive?.close();if(selected)selected.element.hidden=true;
    let seat=terminals.get(row.id);if(!seat){seat=makeSeat(row.id,row);terminals.set(row.id,seat);}seat.row=row;selected=seat;seat.element.hidden=false;node.dataset.detail='true';render();
    await resumeSelected(focus);
  }
  async function resumeSelected(focus=false){
    const seat=selected,request=epoch;if(!seat)return;
    if(seat.row.phase==='running')await claim(false);
    else if(seat.row.phase==='ended'){seat.controlled=false;seat.widget.term.options.disableStdin=true;notice.show('ended');}
    else return;
    if(request!==epoch||selected!==seat)return;
    await fit();if(visible()&&request===epoch&&selected===seat){void attach(seat);if(focus&&seat.controlled)seat.widget.term.focus();}
  }
  async function claim(takeover){
    if(!selected||selected.row.phase!=='running')return;const seat=selected;
    try{Object.assign(seat,await rpc('terminal.claim',{id:seat.id,clientId:developmentClient,takeover}));seat.widget.term.options.disableStdin=!seat.controlled;notice.show(seat.controlled?'controlling':'observer');if(takeover&&seat.controlled){await fit();seat.widget.term.focus();if(desktopTerminalHost())void attach(seat);}}catch(error){seat.controlled=false;seat.widget.term.options.disableStdin=true;report(error);}
  }
  async function fit(){
    const seat=selected;if(!seat||!visible()||!mount.clientWidth||!mount.clientHeight)return;
    seat.widget.fit.fit();const size={rows:seat.widget.term.rows,cols:seat.widget.term.cols},version=++seat.sizeVersion;
    if(!seat.controlled||seat.row.phase!=='running')return;
    seat.sizeLane=seat.sizeLane.catch(()=>{}).then(async()=>{if(version!==seat.sizeVersion)return;await rpc('terminal.resize',{id:seat.id,clientId:developmentClient,lease:seat.lease,...size,...terminalQueryTheme(seat.widget.term)});}).catch(report);await seat.sizeLane;
  }
  async function createTerminal(directory='',project=currentProject()){
    if(!devAvailable()){notice.unavailable();return;}
    if(project.root!==currentProject().root){const target=await context.openProject(project,{hash:'#/terminal'});if(target)await target.view.createTerminal(directory,preferredShell);return;}
    if(creating)return;creating=true;let seat;
    try{await devLoadTerminalFonts();if(!visible())throw {presentation:{key:'dev.terminal_measure_failed'}};
      selected?.stream?.abort();selected?.drive?.close();if(selected)selected.element.hidden=true;seat=makeSeat(devId(),{phase:'starting'});selected=seat;node.dataset.detail='true';render();await new Promise(resolve=>requestAnimationFrame(resolve));
      const dimensions=seat.widget.fit.proposeDimensions();if(!mount.clientWidth||!mount.clientHeight||!dimensions||dimensions.rows<1||dimensions.cols<1)throw {presentation:{key:'dev.terminal_measure_failed'}};seat.widget.fit.fit();
      const row=await rpc('terminal.create',{operationId:seat.id,clientId:developmentClient,directory,shell:preferredShell||undefined,...dimensions});seat.row=row;terminals.set(row.id,seat);await claim(false);await fit();if(visible()){void attach(seat);seat.widget.term.focus();}await refresh();
    }catch(error){if(seat&&!terminals.has(seat.id)){dispose(seat);if(selected===seat)selected=null;}report(error);}finally{creating=false;render();}
  }
  const projectRpc=(project,method,params)=>terminalProjectRpc(project,method,params,currentProject().root);
  let directoryTick=0;
  async function remove(project,row){if(row.phase==='running'&&!await CLATDialog.confirm(devText('close_terminal_confirm')))return;
    try{await projectRpc(project,'terminal.remove',{operationId:devId(),id:row.id,confirmed:true});await refresh();}catch(error){report(error);}}
  async function cleanup(project){const targets=project?[project]:projects,count=targets.reduce((n,p)=>n+p.terminals.filter(row=>row.phase!=='running').length,0);if(!count||!await CLATDialog.confirm(devText('close_ended_confirm',{count})))return;
    const failures=[];for(const row of targets){try{await projectRpc(row,'terminal.removeEnded',{operationId:devId()});}catch(error){failures.push(error);}}
    await refresh();
    if(failures.length===1)report(failures[0]);
    else if(failures.length)report({technical:failures.map(error=>error.technical||error.message).filter(Boolean).join('\n')});}
  function rowMenu(project,row,source){menuClose=terminalMenu(source,[['rename','edit',async()=>{const name=await CLATDialog.prompt(devText('terminal_name'),row.name);if(name)try{await projectRpc(project,'terminal.rename',{id:row.id,name});await refresh();}catch(error){report(error);}}],['copy_id','copy',()=>navigator.clipboard.writeText(row.id).catch(report)],['close_terminal','close',()=>remove(project,row)]]);}
  async function shellMenu(source){try{const data=await rpc('terminal.shells',{});menuClose=terminalMenu(source,data.shells.map(path=>[()=>devText('shell_for_project',{project:currentProject().title,shell:path.split(/[\\/]/).pop()}),'terminal',()=>{preferredShell=path;void createTerminal();}]));}catch(error){report(error);}}
  const attach=seat=>startTerminalStream(seat,{visible,isSelected:()=>selected===seat,refresh,has:()=>terminals.has(seat.id),attach,notice});
  new ResizeObserver(()=>{if(visible())requestAnimationFrame(()=>void fit());}).observe(mount);
  window.addEventListener('clat:workbench-updated',()=>{if(active){if(devAvailable())void refresh();else{selected?.stream?.abort();selected?.drive?.close();notice.unavailable();}}});
  window.addEventListener('clat:projects-updated',()=>{if(visible())void refresh();});
  node.addEventListener('clat:page-enter',async()=>{active=true;await refresh();if(visible())await resumeSelected();});
  const leave=()=>{active=false;epoch++;menuClose?.();globalThis.CLATTerminalMenuClose?.();selected?.stream?.abort();selected?.drive?.close();};node.addEventListener('clat:page-leave',leave);window.addEventListener('clat:development-deactivated',leave);
  window.addEventListener('clat:activated',()=>{if(pageIsOpen(node)){active=true;void refresh();}});
  node.addEventListener('keydown',event=>{if(event.key==='Escape'||mount.contains(event.target))event.stopPropagation();});
  setInterval(()=>{if(!visible())return;directoryTick++;const attached=Boolean(selected&&selected.row.phase==='running'&&((selected.stream&&!selected.stream.signal.aborted)||(selected.drive&&selected.drive.readyState<2)));if(directoryTick%(attached?10:3)===0)void refresh();},1000);
  return {node,open:()=>presentPage(node),openDirectory:async directory=>{presentPage(node);await createTerminal(directory);},selectById:async id=>{presentPage(node);await refresh();const row=currentProject().terminals.find(row=>row.id===id);if(row)await select(row,true);},create:async(directory,shell)=>{preferredShell=shell||preferredShell;presentPage(node);await createTerminal(directory);},fit};
}
function terminalKey(event,seat){
  if(event.type!=='keydown')return true;const mod=/Mac|iPhone|iPad/.test(navigator.platform)?event.metaKey:event.ctrlKey&&event.shiftKey;if(!mod)return true;
  if(['+','=','-','0'].includes(event.key)){event.preventDefault();const settings=readDevTerminalSettings();settings.fontSize=event.key==='0'?14:Math.max(8,Math.min(40,settings.fontSize+(event.key==='-'?-1:1)));void saveDevTerminalSettings(settings).catch(()=>{});return false;}
  if(event.key.toLowerCase()==='c'&&seat.widget.term.hasSelection()){event.preventDefault();void navigator.clipboard.writeText(seat.widget.term.getSelection());return false;}return true;
}

function terminalInputPolicy(error,attempt){
  const code=error?.code||(error?.name==='AbortError'?'timeout':error instanceof TypeError?'network':'internal');
  const definitive=['terminal_observer','terminal_sequence','terminal_ended','terminal_missing','terminal_input_large','host_closed'].includes(code)||Boolean(error?.authentication);
  if(definitive||attempt>3)return {action:'demote'};
  return {action:'retry',delay:200*2**(attempt-1)};
}
function wireTerminalSeat(seat,{report,fit,notice,isVisible}){
    seat.pendingInput='';
    const flush=()=>{
      seat.inputLane=seat.inputLane.then(async()=>{if(!seat.controlled||seat.row.phase!=='running'){seat.pendingInput='';return;}
        while(seat.pendingInput){
          const payload=seat.pendingInput;seat.pendingInput='';let start=0,attempt=1;
          while(start<payload.length){
            let end=Math.min(start+16000,payload.length);if(end<payload.length&&/[\uD800-\uDBFF]/.test(payload[end-1]))end--;
            const chunk=payload.slice(start,end),controller=new AbortController(),timer=setTimeout(()=>controller.abort(),10000);
            try{const result=await rpc('terminal.input',{id:seat.id,clientId:developmentClient,lease:seat.lease,sequence:seat.sequence,data:chunk},{signal:controller.signal});clearTimeout(timer);seat.sequence=result.sequence;start=end;}
            catch(error){clearTimeout(timer);const policy=terminalInputPolicy(error,attempt++);if(policy.action==='demote'){seat.controlled=false;seat.widget.term.options.disableStdin=true;seat.pendingInput='';report(error);return;}await new Promise(resolve=>setTimeout(resolve,policy.delay));}
          }
        }
      }).catch(error=>{seat.controlled=false;seat.widget.term.options.disableStdin=true;report(error);});
    };
    seat.flushInput=flush;
    seat.widget.term.onData(data=>{
      if(data.length>2*1024*1024){notice.show('input_large');return;}
      if(desktopTerminalHost()&&seat.controlled&&seat.drive&&seat.drive.readyState<2){
        if(seat.drive.readyState===WebSocket.OPEN)sendDriveBytes(seat.drive,data);else seat.pendingInput+=data;
        return;
      }
      seat.pendingInput+=data;flush();
    });
    seat.widget.term.attachCustomKeyEventHandler(event=>terminalKey(event,seat));
    seat.unsubscribe=terminalAppearance.subscribe(async options=>{Object.assign(seat.widget.term.options,options);if(isVisible()){await fit();seat.widget.term.refresh(0,seat.widget.term.rows-1);}});
  }

async function terminalProjectRpc(project,method,params,localRoot){
    if(project.root===localRoot)return rpc(method,params);
    let route=project.route_id;if(!route)route=(await rpc('workspace.open',{root:project.root,trust:false})).id;
    const response=await fetch('/workspace/'+encodeURIComponent(route)+'/api/'+method,{method:'POST',headers:{...authHeaders(),'Content-Type':'application/json'},body:JSON.stringify(params)}),reply=await response.json();if(!reply.ok)throw Object.assign(new Error(reply.error?.message),{presentation:reply.error?.presentation,technical:reply.error?.message});return reply.value;
  }

async function readTerminalOutput(seat,{visible,isSelected,refresh,has,attach,notice}){
  if (typeof context !== 'undefined' && context.sessionRoute) return;
    seat.stream?.abort();const controller=new AbortController();seat.stream=controller;
    try{const response=await fetch(workspacePrefix+'/api/terminal/'+seat.id+'/'+seat.offset,{headers:authHeaders(),signal:controller.signal});if(!response.ok||!response.body){await refresh();return;}const reader=response.body.getReader(),decoder=new TextDecoder();let buffer='';
      while(!controller.signal.aborted){const {done,value}=await reader.read();if(done)break;buffer+=decoder.decode(value,{stream:true});let end;
        while((end=buffer.indexOf('\n\n'))!==-1){const frame=parseSseBlock(buffer.slice(0,end));buffer=buffer.slice(end+2);if(!frame)continue;const chunk=JSON.parse(frame.data);if(controller.signal.aborted||(seat.drive&&seat.drive.readyState<2))return;
          if(chunk.reset){seat.widget.term.reset();notice.show('history_truncated');}await new Promise(resolve=>seat.widget.term.write(Uint8Array.from(atob(chunk.data),c=>c.charCodeAt(0)),resolve));seat.offset=chunk.offset;
          if(chunk.ended){seat.outputComplete=true;seat.row.phase='ended';seat.controlled=false;seat.widget.term.options.disableStdin=true;notice.show('ended');await refresh();return;}
          if(seat.row.phase==='running'&&chunk.lease!==seat.lease){seat.controlled=false;seat.widget.term.options.disableStdin=true;notice.show('observer');}
        }
      }
      if(!controller.signal.aborted&&visible()&&isSelected()){await refresh();if(has())setTimeout(()=>{if(visible()&&isSelected())void attach(seat);},1000);}
    }catch(error){if(!controller.signal.aborted){notice.show('disconnected');if(visible()&&isSelected())setTimeout(()=>{if(visible()&&isSelected()&&has())void attach(seat);},1500);}}finally{if(seat.stream===controller)seat.stream=null;}
  }

function startTerminalStream(seat,ports){
  if(desktopTerminalHost()&&seat.controlled&&seat.row.phase==='running'){openDesktopTerminalDrive(seat,ports);return seat.reading;}
  if(seat.drive){const socket=seat.drive;seat.drive=null;socket.close();}
  if(seat.reading&&seat.stream&&!seat.stream.signal.aborted)return seat.reading;
  const generation=(seat.attachVersion||0)+1;seat.attachVersion=generation;
  const previous=seat.reading||Promise.resolve();
  const reading=previous.catch(()=>{}).then(()=>{if(generation!==seat.attachVersion||seat.outputComplete||!ports.visible()||!ports.isSelected())return;return readTerminalOutput(seat,ports);});
  seat.reading=reading;void reading.finally(()=>{if(seat.reading===reading)seat.reading=null;}).catch(()=>{});return reading;
}

// ime-composition-step:start
function imeCompositionStep(state,key){
  if(key===state.previous){
    if(!state.followUp)return {skip:true,state};
    return {skip:false,state:{previous:key,followUp:false}};
  }
  return {skip:false,state:{previous:key,followUp:true}};
}
// ime-composition-step:end
function imeCompositionKey(helper){
  const buffer=helper._bufferService&&helper._bufferService.buffer;
  const cell=helper._renderService&&helper._renderService.dimensions&&helper._renderService.dimensions.css&&helper._renderService.dimensions.css.cell;
  if(!buffer||!cell)return '';
  const col=Math.min(buffer.x,helper._bufferService.cols-1);
  const text=helper._compositionView?helper._compositionView.textContent:'';
  return [buffer.y,col,Math.round(cell.width*100),Math.round(cell.height*100),text].join(':');
}
function calmTerminalIme(term){
  const helper=term._core&&term._core._compositionHelper;
  if(!helper||typeof helper.updateCompositionElements!=='function'||helper.clatImeCalm)return;
  helper.clatImeCalm=true;
  const original=helper.updateCompositionElements;
  let state={previous:'',followUp:false};
  helper.updateCompositionElements=function(force){
    if(!this._isComposing){state={previous:'',followUp:false};return;}
    const key=imeCompositionKey(this);
    if(!key)return original.call(this,force);
    const step=imeCompositionStep(state,key);
    state=step.state;
    if(step.skip)return;
    return original.call(this,force);
  };
}
function swallowHostAnsweredQueries(term){
  const done=()=>true;
  const parser=term.parser;
  parser.registerCsiHandler({final:'c'},done);
  parser.registerCsiHandler({prefix:'>',final:'c'},done);
  parser.registerCsiHandler({intermediates:'$',final:'p'},done);
  parser.registerCsiHandler({prefix:'?',intermediates:'$',final:'p'},done);
  parser.registerCsiHandler({final:'n'},done);
  parser.registerCsiHandler({prefix:'?',final:'n'},done);
  for(const code of [10,11,12])parser.registerOscHandler(code,data=>String(data).split(';').some(slot=>slot==='?'));
}
function resolvedTerminalColor(value){
  if(typeof value!=='string'||!value.trim()||!document.body)return '';
  const probe=document.createElement('span');
  probe.style.color=value;probe.hidden=true;document.body.append(probe);
  const color=getComputedStyle(probe).color;probe.remove();
  const match=/rgba?\((\d+),\s*(\d+),\s*(\d+)/.exec(color);
  if(!match)return '';
  return '#'+match.slice(1,4).map(channel=>Number(channel).toString(16).padStart(2,'0')).join('');
}
function terminalQueryTheme(term){
  const theme=term.options.theme||{};
  const foreground=resolvedTerminalColor(theme.foreground),background=resolvedTerminalColor(theme.background),cursor=resolvedTerminalColor(theme.cursor||theme.foreground);
  return {...(foreground?{foreground}:{}),...(background?{background}:{}),...(cursor?{cursor}:{}),cursorBlink:term.options.cursorBlink===true};
}
function desktopTerminalHost(){
  const kind=document.documentElement?.dataset?.webview;
  return kind==='wkwebview'||kind==='webview2'||kind==='webkitgtk';
}
function sendDriveBytes(socket,text){
  const encoded=new TextEncoder().encode(text);
  for(let start=0;start<encoded.length;start+=16000)socket.send(encoded.subarray(start,start+16000));
}
function driveHello(clientId,lease){
  const client=new TextEncoder().encode(clientId),hello=new Uint8Array(2+client.length+8),view=new DataView(hello.buffer);
  view.setUint16(0,client.length);hello.set(client,2);view.setBigUint64(2+client.length,BigInt(lease));return hello;
}
function openDesktopTerminalDrive(seat,ports){
  if (typeof context !== 'undefined' && context.sessionRoute) return;
  if(seat.driveOpening||(seat.drive&&seat.drive.readyState<2))return;
  seat.driveOpening=true;seat.stream?.abort();
  void developmentClientSession.ready.then(()=>{
    seat.driveOpening=false;
    if(seat.disposed||!seat.controlled||seat.row.phase!=='running'||!ports.visible()||!ports.isSelected())return;
    if(seat.drive&&seat.drive.readyState<2)return;
    const url=(location.protocol==='https:'?'wss://':'ws://')+location.host+(typeof workspacePrefix==='string'?workspacePrefix:'')+'/api/terminal/'+encodeURIComponent(seat.id)+'/drive';
    const socket=new WebSocket(url);socket.binaryType='arraybuffer';seat.drive=socket;
    socket.onopen=()=>{socket.send(driveHello(developmentClientSession.id,seat.lease));if(seat.pendingInput){sendDriveBytes(socket,seat.pendingInput);seat.pendingInput='';}};
    socket.onmessage=event=>{
      if(seat.disposed||seat.drive!==socket)return;seat.driveFailed=0;
      if(typeof event.data==='string'){applyDriveNote(seat,ports,socket,event.data);return;}
      seat.widget.term.write(new Uint8Array(event.data));
    };
    socket.onclose=()=>{
      if(seat.drive!==socket)return;seat.drive=null;
      if(seat.disposed||seat.outputComplete||!ports.visible()||!ports.isSelected())return;
      if(seat.controlled&&(seat.driveFailed||0)<2){seat.driveFailed=(seat.driveFailed||0)+1;openDesktopTerminalDrive(seat,ports);return;}
      void fallBackFromDrive(seat,ports);
    };
  });
}
function applyDriveNote(seat,ports,socket,text){
  let note={};try{note=JSON.parse(text);}catch(_){return;}
  if(note.reset){seat.widget.term.reset();ports.notice.show('history_truncated');}
  if(note.ended){seat.outputComplete=true;seat.row.phase='ended';seat.controlled=false;seat.widget.term.options.disableStdin=true;ports.notice.show('ended');void ports.refresh();socket.close();}
  if(note.observer){seat.controlled=false;seat.widget.term.options.disableStdin=true;ports.notice.show('observer');socket.close();}
}
async function fallBackFromDrive(seat,ports){
  if(seat.controlled){
    try{const row=await rpc('terminal.claim',{id:seat.id,clientId:developmentClientSession.id});seat.lease=row.lease;seat.sequence=row.sequence;seat.controlled=row.controlled===true;seat.widget.term.options.disableStdin=!seat.controlled;}catch(_){}
  }
  if(!seat.disposed&&ports.visible()&&ports.isSelected()){void readTerminalOutput(seat,ports);if(seat.pendingInput)seat.flushInput?.();}
}
