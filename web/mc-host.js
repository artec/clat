// Per-view controller. A child route never falls back to the main composer.
function mcPrefix(method, scoped, project, session) {
  if (method === 'host.describe') return '';
  if (!scoped) return project;
  if (/^(workspace\.|git\.worktree\.|session\.(routes|list|open|release|worktree|worktree_boundary|handoff)$)/.test(method)) return project;
  return session;
}

function mcLabel(key) { return CLATI18n.t('mc.' + key); }
function mcBind(node, prop, label) {
  const read = () => typeof label === 'function' ? label() : label;
  const key = ['aria-label','title'].includes(prop) ? '@'+prop : prop;
  if (key !== prop) CLATI18n.attribute(node,prop,read);
  else CLATI18n.bind(node,prop,read);
  return () => {
    const binding = node.__clatBindings?.get(key);
    if (binding?.compute === read) binding.compute = null;
  };
}
const mcConfirm = text => CLATDialog.confirm(text);
function mcUuid() {
  if (globalThis.crypto.randomUUID) return globalThis.crypto.randomUUID();
  const bytes = globalThis.crypto.getRandomValues(new Uint8Array(16));
  bytes[6] = (bytes[6] & 15) | 64;
  bytes[8] = (bytes[8] & 63) | 128;
  return Array.from(bytes,(b,i)=>([4,6,8,10].includes(i)?'-':'')+b.toString(16).padStart(2,'0')).join('');
}

function mcChoice(owner, mode, session) {
  const options = ['local','new','carry','fork'].map(id => ({
    id, type: id === 'local' ? 'local' : 'new', label: () => mcLabel(id), enabled: id !== 'fork' || Boolean(session),
  }));
  return {version:1,subject:owner,revision:mcUuid(),selected:mode,busy:false,options};
}

function mcAction(label, run, cls = 'context-pill') {
  const button = el('button',cls,label);
  button.type = 'button';
  button.addEventListener('click',async () => {
    if (!context.isActive() || button.disabled) return;
    button.disabled = true;
    try { await run(); } catch (error) { updateRunState(error.message); }
    finally { button.disabled = false; }
  });
  return button;
}

function mcRoutes(list) {
  const rows = new Map();
  const open = route => context.openProject({route_id:context.route + '/session/' + route});
  list.append(mcAction(()=>mcLabel('fresh'),async () => {
    const expectedNavigation = context.navigationToken();
    const created = await rpc('session.open',{fresh:true});
    await context.openProject({route_id:context.route + '/session/' + created.route_id},{expectedNavigation});
  }));
  if (context.sessionRoute) list.append(mcAction(()=>mcLabel('primary'),()=>context.openProject({route_id:context.route})),
    el('small','settings-note',()=>mcLabel('plugins')));
  function create(route) {
    const root = el('div','mc-line'), seat = el('span');
    const row = {root, route};
    row.link = mcAction(()=>mcLabel('open'),()=>open(route));
    row.release = mcAction(()=>mcLabel('release'),async () => {
      if (!await mcConfirm(mcLabel('release'))) return;
      await rpc('session.release',{route_id:route});
    });
    root.append(row.link,seat,row.release);
    row.status = createMcSessionStatus(seat,{bind:mcBind,emit:event=>{
      if (context.isActive() && mcViewIntent('attention',row.view,event)) void open(route).catch(e=>updateRunState(e.message));
    }});
    list.append(root);
    return row;
  }
  return routes => {
    const ids = new Set(routes.map(r=>r.route_id));
    for (const [id,row] of rows) if (!ids.has(id)) {
      row.status.destroy(); row.root.remove(); rows.delete(id);
    }
    routes.forEach((item,index)=>{
      const id = item.route_id, row = rows.get(id) || create(id);
      rows.set(id,row);
      const title = state.sessions.find(s=>s.id === item.session_id)?.title;
      const signature = JSON.stringify([item,title,index]);
      if (row.signature === signature) return;
      row.signature = signature;
      CLATI18n.bind(row.link,'textContent',()=> title || CLATI18n.t('web.untitled_session')+' '+(index+1));
      row.link.setAttribute('aria-current',String(context.sessionRoute === id));
      row.release.hidden = Boolean(item.offline || item.active_run) || context.sessionRoute === id;
      row.link.disabled = Boolean(item.offline);
      row.view = mcRouteStatus(item,mcUuid(),{
        workspace:state.workbench?.project?.name || '',status:key=>()=>mcLabel(key),
        accessible:key=>()=>[title,mcLabel(key)].filter(Boolean).join(' · '),open:()=>mcLabel('open'),
      });
      row.status.update(row.view);
    });
  };
}

function mcSyncOptionIcons(panel) {
  if (typeof svgIcon !== 'function' || !panel?.querySelectorAll) return;
  const icons = ['folder', 'branch', 'copy', 'history'];
  [...panel.querySelectorAll('.mc-workspace-picker__option')].forEach((button, index) => {
    if (!icons[index] || !button.prepend || button.querySelector?.('.mc-option-icon')) return;
    const icon = svgIcon(icons[index]);
    icon.classList?.add('mc-option-icon');
    button.prepend(icon);
  });
}

function mcInstallPickerPopup(seat) {
  const container = seat?.querySelector?.('.mc-workspace-picker');
  const trigger = seat?.querySelector?.('.mc-workspace-picker__trigger');
  const panel = seat?.querySelector?.('.mc-workspace-picker__panel');
  if (!container || !trigger || !panel || panel.dataset?.mcPopupInstalled) return;
  if (panel.dataset) panel.dataset.mcPopupInstalled = 'true';
  if (typeof CLATI18n.attribute === 'function' && panel.setAttribute) {
    CLATI18n.attribute(panel, 'data-heading', () => mcLabel('environment'));
    CLATI18n.attribute(panel, 'aria-label', () => mcLabel('environment'));
  }
  const position = () => {
    if (panel.hidden || typeof positionUsagePopover !== 'function') return;
    positionUsagePopover(panel, trigger, 'left');
  };
  let closing = false;
  const close = (restoreFocus = false) => {
    if (panel.hidden || closing) return;
    closing = true;
    try {
      if (restoreFocus && typeof KeyboardEvent === 'function') {
        container.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: false }));
      } else if (typeof FocusEvent === 'function') {
        container.dispatchEvent(new FocusEvent('focusout', { relatedTarget: document.body || document.documentElement }));
      }
    } finally { closing = false; }
  };
  const syncOpen = () => {
    mcSyncOptionIcons(panel);
    if (panel.hidden) return;
    if (typeof activeComposerPopup !== 'undefined' && activeComposerPopup) activeComposerPopup.close();
    position();
  };
  if (typeof MutationObserver === 'function') {
    new MutationObserver(syncOpen).observe(container, { attributes: true, attributeFilter: ['data-open'] });
    new MutationObserver(() => mcSyncOptionIcons(panel)).observe(panel, { childList: true });
  }
  if (typeof ResizeObserver === 'function' && typeof dom !== 'undefined' && dom['composer-shell']) {
    const observer = new ResizeObserver(position);
    observer.observe(panel);
    observer.observe(dom['composer-shell']);
  }
  if (typeof document.addEventListener === 'function') {
    document.addEventListener('pointerdown', event => {
      if (panel.hidden || !context.isActive()) return;
      const target = event?.target;
      if (target && (seat.contains?.(target) || panel.contains?.(target))) return;
      close(false);
    });
    document.addEventListener('keydown', event => {
      if (closing || event.key !== 'Escape' || event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
      if (panel.hidden || !context.isActive()) return;
      event.preventDefault();
      event.stopPropagation();
      close(true);
    }, true);
  }
  if (typeof window.addEventListener === 'function') {
    window.addEventListener('resize', position);
    window.addEventListener('popstate', () => close(false));
    window.addEventListener('clat:project-activated', () => close(false));
  }
  syncOpen();
}

function createMcHost() {
  const routes = document.getElementById('mc-routes'), seat = document.getElementById('mc-picker');
  const drafts = new Map();
  let started = false, model, picker, revision, timer, automatic = false;
  const reset = mcAction(undefined,()=>{
    const draft = drafts.get(composerScope);
    if (!draft || draft.sending || model?.subject !== composerScope) return;
    mcSaveAttempt(mcStorageKey(),null);
    drafts.delete(composerScope);
    refresh();
  },'context-pill mc-reset-attempt');
  if (typeof svgIcon === 'function' && reset.append) reset.append(svgIcon('return'));
  if (typeof CLATI18n.attribute === 'function' && reset.setAttribute) {
    CLATI18n.attribute(reset,'title',()=>mcLabel('reset'));
    CLATI18n.attribute(reset,'aria-label',()=>mcLabel('reset'));
  }
  reset.hidden = true;
  seat?.after(reset);
  function refresh() {
    if (!picker || !composerScope) return;
    const key = mcStorageKey();
    if (key && !drafts.has(composerScope)) {
      const pending = mcReadAttempt(key);
      if (pending) drafts.set(composerScope,pending);
    }
    const draft = drafts.get(composerScope);
    const mode = draft?.mode || 'local';
    if (seat?.dataset) seat.dataset.mode = mode;
    reset.hidden = !draft || draft.sending || !(draft.saved || draft.attempt);
    if (model && model.subject === composerScope && model.selected === mode &&
        model.busy === Boolean(draft?.sending) && model.options.at(-1).enabled === Boolean(state.sessionId)) return;
    model = mcChoice(composerScope,mode,state.sessionId);
    model.busy = Boolean(draft?.sending);
    picker.update(model);
    const trigger = seat?.querySelector?.('.mc-workspace-picker__trigger');
    if (trigger) {
      // 使用与输入框兄弟控件同源的内联 SVG，避免受 CSP img-src 禁止 data: URI 拦截。
      if (typeof svgIcon === 'function' && trigger.prepend && !trigger.querySelector?.('.mc-picker-icon')) {
        const icon = svgIcon('branch');
        icon.classList?.add('mc-picker-icon');
        trigger.prepend(icon);
      }
      if (typeof CLATI18n.attribute === 'function') {
        CLATI18n.attribute(trigger,'title',()=>mcLabel(mode));
      }
      mcInstallPickerPopup(seat);
      mcSyncOptionIcons(seat?.querySelector?.('.mc-workspace-picker__panel'));
    }
  }
  function enable(capabilities) {
    if (started || !capabilities.includes('session-routes-v1')) return;
    started = true;
    context.parallelSessions = true;
    state.mcHandoff = capabilities.includes("linked-handoff-v1");
    const render = mcRoutes(document.getElementById('mc-list'));
    let last = [];
    routes.hidden = false;
    routes.open = Boolean(context.sessionRoute);
    async function poll() {
      clearTimeout(timer);
      if (!context.isActive()) return;
      const request = revision = {};
      try {
        const {routes:items} = await rpc('session.routes',{});
        if (request !== revision || !context.isActive()) return;
        last = items;
        context.parallelRows = items;
        context.changed?.();
        render(items);
        if (items.some(item=>item.approval_pending || item.question_pending)) routes.open = true;
      } catch (_) {
        if (revision === request && context.isActive()) {
          context.parallelRows = last.map(row=>({...row,active_run:undefined,offline:true}));
          context.changed?.();
          render(context.parallelRows);
        }
      }
      if (request === revision) timer = setTimeout(poll,routes.open ? 2500 : 8000);
    }
    window.addEventListener('clat:activated',poll);
    routes.addEventListener('toggle',poll);
    void poll();
    if (!capabilities.includes('managed-worktrees-v1') || !seat) return;
    // Non-Git projects retain the parallel session controls.
    automatic = capabilities.includes('automatic-worktrees-v1');
    void rpc('git.worktree.list',{}).then(()=>{seat.hidden=false;}).catch(()=>{seat.hidden=true;});
    picker = createMcWorkspacePicker(seat,{bind:mcBind,emit:event=>{
      const choice = mcViewIntent('choose',model,event);
      if (!choice || !context.isActive() || choice.subject !== composerScope || choice.id === model.selected) return;
      mcSaveAttempt(mcStorageKey(),null);
      if (choice.id === 'local') drafts.delete(composerScope);
      else drafts.set(composerScope,{mode:choice.id,session:state.sessionId});
      refresh();
    }});
    window.addEventListener('clat:workbench-updated',refresh);
    refresh();
  }
  // Only a definitive refusal can redirect a send. Never retry an ambiguous admission locally.
  async function isolate(input,params,current) {
    const {owner,text,images,composerGeneration,interjecting} = input;
    if (!automatic || state.sessionId || state.runActive || interjecting || images.length ||
        params.references?.length || params.sessionShares?.length || sessionSharesFor(owner).length ||
        text.startsWith('/') || !text.trim()) return false;
    const valid = () => current() && composerOwns(owner) && composerGeneration === state.composerGeneration;
    if (!valid() || drafts.has(owner)) return true;
    const policy = await rpc('git.worktree.auto.policy',{}).catch(()=>null);
    if (!valid() || drafts.has(owner) || state.sessionId || state.runActive) return true;
    if (!policy?.enabled) return false;
    const intent = {action:'managed',operationId:mcUuid(),clientMessageId:params.clientMessageId};
    const args = {automatic:true,operationId:intent.operationId,intent,
      routeId:context.sessionRoute || null,selection:state.selectionGeneration};
    const prompt = composerSubmissionParams(text,[],intent.clientMessageId);
    drafts.set(owner,{mode:'new',session:state.sessionId,attempt:{text,args,prompt}});
    await send(input);
    return true;
  }
  async function send(input) {
    const draft = drafts.get(input.owner);
    if (!draft || draft.sending) return;
    const token = context.navigationToken();
    const current = () => context.isActive() && token === context.navigationToken() &&
      composerOwns(input.owner) && input.composerGeneration === state.composerGeneration && draft.session === state.sessionId;
    if (input.images.length || sessionSharesFor(input.owner).length || input.text.startsWith('/') || !input.text.trim()) {
      updateRunState(mcLabel('text')); return;
    }
    if (draft.attempt && draft.attempt.text !== input.text) { updateRunState(mcLabel('changed')); return; }
    const key = mcStorageKey();
    draft.sending = true;
    refresh();
    try {
      if (draft.saved) {
        if (draft.saved.digest !== await mcTextDigest(input.text) || !current()) {
          updateRunState(mcLabel('changed')); return;
        }
        draft.attempt = {text:input.text,args:draft.saved.args,prompt:{text:input.text,
          summaryLocale:draft.saved.locale,clientMessageId:draft.saved.args.intent.clientMessageId}};
      }
      if (!draft.attempt) draft.attempt = await mcPreview(draft,input.text,current);
      if (!draft.attempt || !current()) return;
      const {args,prompt} = draft.attempt;
      if (key && globalThis.crypto.subtle && !draft.saved) {
        draft.saved = {args,locale:prompt.summaryLocale,digest:await mcTextDigest(input.text)};
        if (!current()) return;
        mcSaveAttempt(key,{mode:draft.mode,session:draft.session,saved:draft.saved});
      }
      const task = args.automatic
        ? await rpc('git.worktree.auto.create',{operationId:args.operationId,clientMessageId:args.intent.clientMessageId,
            routeId:args.routeId,selection:args.selection})
        : await rpc('git.worktree.apply',args);
      if (!current() || (!args.automatic && !await mcMount(task,current)) || !current()) return;
      const result = await rpc('session.worktree',{operationId:task.operationId,prompt});
      if (!result.admission || !current()) return;
      const destination = mcTaskRoute(result.api_prefix);
      mcSaveAttempt(key,null);
      drafts.delete(input.owner);
      clearOwnedSubmittedText(input.owner,input.composerGeneration);
      await context.openProject({route_id:destination},{expectedNavigation:token});
    } catch (error) {
      if (current()) updateRunState(error.message);
    } finally { draft.sending = false; refresh(); }
  }
  return {enable,isolate,selected(owner){ refresh(); return drafts.has(owner); },send};
}

function mcFiles(files) {
  return files.length <= 20 ? files : [...files.slice(0,20),CLATI18n.t('mc.files_total',{count:files.length})];
}

async function mcPreview(draft,text,current) {
  const intent = {action:'managed',operationId:mcUuid(),clientMessageId:mcUuid(),carry:draft.mode==='carry'};
  if (draft.mode === 'fork') {
    intent.sourceSession = draft.session;
    intent.sourceBoundary = (await rpc('session.worktree_boundary',{id:draft.session})).boundary;
  }
  const view = await rpc('git.worktree.preview',intent);
  const description = [mcLabel('create'),mcLabel(draft.mode),view.cwd,view.head,
    mcLabel(intent.carry?'included':'excluded'),...mcFiles(view.files)].join('\n');
  if (!current() || !await mcConfirm(description)) return null;
  return {text,args:{operationId:intent.operationId,intent,confirmation:view.confirmation},
    prompt:composerSubmissionParams(text,[],intent.clientMessageId)};
}

function mcTaskRoute(prefix) {
  if (!/^\/workspace\/(default|[a-f0-9-]{36})\/session\/[a-f0-9-]{36}$/.test(prefix)) throw CLATI18n.error(mcLabel('changed'));
  return prefix.slice('/workspace/'.length);
}

async function mcMount(task,current) {
  try { return await rpc('workspace.open',{root:task.cwd,trust:false}); }
  catch (error) {
    if (!worktreeMustConfirmTrust(error)) throw error;
    if (!current() || !await mcConfirm(mcLabel('trust')+'\n'+task.cwd) || !current()) return null;
    return rpc('workspace.open',{root:task.cwd,trust:true});
  }
}

function mcReviewRow(host,row) {
  const node = el('div'), task = row.task, token = host.token;
  const current = () => host.connected() && token === host.token && context.isActive();
  const model = {version:1,subject:mcUuid(),revision:mcUuid(),busy:false,title:()=>mcLabel('task'),
    workspace:task.cwd,summary:task.head,actions:['diff','directory','branch','bringBack','cleanup'].map(id=>({
      id,label:()=>mcLabel(id),enabled:['diff','directory'].includes(id) ||
        (!row.running && !(task.protected && ['cleanup','branch'].includes(id))),
    }))};
  const card = createMcReviewCard(node,{bind:mcBind,emit:async event=>{
    if (!current() || !mcViewIntent('review',model,event)) return;
    model.busy = true; card.update(model);
    try {
      if (event.id === 'directory') {
        // The shared dialog closes when requesting trust. Recheck focus independently.
        const navigation = context.navigationToken();
        const active = () => context.isActive() && context.navigationToken() === navigation;
        const mounted = await mcMount(task,active);
        if (!mounted || !active()) return;
        let route;
        try {
          const attached = await rpc('session.worktree',{operationId:task.operationId});
          route = mcTaskRoute(attached.api_prefix);
        } catch (error) {
          if (!task.sourceSession || !active() || error.presentation?.key !== 'worktree.fork_invalid') throw error;
          if (!await mcConfirm(mcLabel('folder_only')) || !active()) return;
          route = mounted.id;
        }
        await context.openProject({route_id:route},{expectedNavigation:navigation});
      } else await mcResult(task,event.id);
    } catch (error) { if (current()) host.fail(error); else updateRunState(error.message); }
    finally { if (current()) { model.busy = false; card.update(model); } else card.destroy(); }
  }});
  card.update(model);
  if (state.mcHandoff) {
    // Do not mount or trust a project merely to discover handoff candidates.
    if (row.workspaceId) {
      void postWorkspace('/workspace/'+row.workspaceId,'session.list',{}).then(({sessions})=>{
        if (current() && sessions.some(s=>!s.archived)) {
          node.append(mcAction(()=>mcLabel('toLocal'),()=>mcHandoff(task,'local')));
        }
      }).catch(()=>{}); // The target may have been reclaimed since listing.
    }
    if (state.sessionId) node.append(mcAction(()=>mcLabel('toTask'),()=>mcHandoff(task,'worktree')));
  }
  return node;
}

async function mcResult(task,id) {
  const token = context.navigationToken();
  const current = () => context.isActive() && token === context.navigationToken();
  const action = ({diff:'inspect',bringBack:'return'})[id] || id;
  const params = {operationId:task.operationId,path:task.path,action};
  if (action === 'branch') {
    params.branch = await CLATDialog.prompt(mcLabel('branch'));
    if (!params.branch || !current()) return;
  }
  const view = await rpc('git.worktree.review',params);
  if (!current()) return;
  const text = [mcLabel(id),view.path,view.head,params.branch,...mcFiles(view.files || [mcLabel('manual')]),view.content].filter(Boolean).join('\n');
  if (id === 'diff') return CLATDialog.panel(()=>mcLabel(id),el('pre','',text));
  if (!await mcConfirm(text) || !current()) return;
  if (action === 'cleanup' && view.workspaceId) {
    if (!await mcConfirm(mcLabel('disconnect')+'\n'+view.cwd) || !current()) return;
    for (const route_id of view.attached || []) {
      await postWorkspace('/workspace/'+view.workspaceId,'session.release',{route_id});
      if (!current()) return;
    }
  }
  await rpc('git.worktree.finish',{...params,confirmation:view.confirmation,confirmed:true,requestId:mcUuid()});
  if (current()) openWorktreeDialog();
}

async function mcHandoff(task,direction) {
  const navigation = context.navigationToken(), session = state.sessionId;
  const current = () => context.isActive() && context.navigationToken() === navigation && session === state.sessionId;
  const mounted = await mcMount(task,current);
  if (!mounted || !current()) return;
  const source = direction === 'local' ? await mcHandoffSource(mounted.id,current) : session;
  if (!source || !current()) return;
  const args = {operationId:task.operationId,direction,source};
  const view = await rpc('session.handoff',args);
  if (!current() || !await mcConfirm([mcLabel('linked'),view.from,'→ '+view.to,view.head].join('\n')) || !current()) return;
  const result = await rpc('session.handoff',{...args,confirmation:view.confirmation,confirmed:true});
  if (!current()) return;
  const workspace = direction === 'local' ? context.route : mounted.id;
  await context.openConversation(result.session_id,false,workspace,true);
}

async function mcHandoffSource(workspace,current) {
  const {sessions} = await postWorkspace('/workspace/'+workspace,'session.list',{});
  if (!current()) return;
  const rows = sessions.filter(s=>!s.archived);
  if (!rows.length) throw CLATI18n.error(mcLabel('unavailable'));
  if (rows.length === 1) return rows[0].id;
  const body = el('div');
  let choice;
  rows.forEach((s,i)=>body.append(mcAction(()=>s.title || CLATI18n.t('web.untitled_session')+' '+(i+1),()=>{
    choice=s.id;
    body.closest('dialog')?.close();
  })));
  await CLATDialog.panel(()=>mcLabel('choose'),body);
  return choice;
}

// Persist only the confirmed intent and a text digest. Never duplicate the
// draft or recover a request in a different project or view.
function mcStorageKey() {
  if (typeof composerDraftKey === 'undefined' || !composerDraftKey) return null;
  return 'clat.worktree.attempt.v1.'+composerDraftKey;
}
function mcReadAttempt(key) {
  try {
    const attempt = JSON.parse(sessionStorage.getItem(key));
    return attempt?.saved?.args?.intent?.action === 'managed' && attempt.session === state.sessionId ? attempt : null;
  } catch (_) { return null; }
}
function mcSaveAttempt(key,value) {
  if (!key) return;
  try {
    if (value) sessionStorage.setItem(key,JSON.stringify(value));
    else sessionStorage.removeItem(key);
  } catch (_) { /* the in-memory attempt still owns retries */ }
}
async function mcTextDigest(text) {
  const bytes = await globalThis.crypto.subtle.digest('SHA-256',new TextEncoder().encode(text));
  return Array.from(new Uint8Array(bytes)).join('.');
}
