// Session identity is scoped to one workspace, including when projects have
// matching session IDs. Only the selected view owns navigation and its draft.
function projectSummaries(views,active,directory,activity=new Map()) {
  const result = new Map();
  for (const ctx of views.values()) {
    const primary = views.get(ctx.route);
    const current = active.route === ctx.route ? active : primary || ctx;
    if (!current.view || result.has(ctx.route)) continue;
    const row = directory.find(item=>item.route_id === ctx.route);
    const summary = {...(primary?.view || current.view).summary()};
    const runningSessions = new Set();
    if (summary.runningSession) runningSessions.add(summary.runningSession);
    if (!primary && !activity.has(ctx.route) && row?.run_active && row.active_session_id) runningSessions.add(row.active_session_id);
    for (const child of views.values()) {
      if (child.route !== ctx.route || !child.sessionRoute) continue;
      const id = child.view?.summary().runningSession;
      if (id) runningSessions.add(id);
    }
    summary.pending ||= current.view.summary().pending;
    summary.running ||= !primary && row?.compacting;
    mergeSessionActivity(summary,runningSessions,activity.get(ctx.route) || []);
    result.set(ctx.route,{...current,view:{...current.view,summary:()=>summary}});
  }
  for (const [route,rows] of activity) {
    if (result.has(route) || !rows.length) continue;
    const summary = {};
    mergeSessionActivity(summary,new Set(),rows);
    result.set(route,{view:{summary:()=>summary,navigation:()=>({})}});
  }
  return result;
}

function mergeSessionActivity(summary,running,rows) {
  summary.sessionStates = new Map();
  for (const {session_id:id,state} of rows) {
    if (state === 'idle') continue;
    if (id) summary.sessionStates.set(id,state);
    if (state === 'offline') continue;
    if (id) running.add(id);
    summary.running = true;
    if (state === 'approval' || state === 'question') summary.pending = true;
  }
  summary.runningSessions = running;
  summary.running = Boolean(summary.running || running.size);
}

// One status request for the whole window. Never hold an SSE connection
// open on each attached session just to draw its sidebar indicator.
function watchSessionActivity(read, publish, schedule) {
  let last = new Map();
  async function poll() {
    let next;
    try {
      next = new Map(Object.entries(await read()));
    } catch {
      next = new Map([...last].map(([key,rows])=>[key,rows.map(row=>({...row,state:'offline'}))]));
    }
    const changed = new Set([...last.keys(), ...next.keys()]);
    for (const key of changed) {
      if (JSON.stringify(last.get(key) || []) === JSON.stringify(next.get(key) || [])) changed.delete(key);
    }
    last = next;
    try { if (changed.size) publish(next,changed); }
    finally { schedule(poll,2500); }
  }
  void poll();
}

// Keep only the identity needed by Back/Forward once the Host has retired
// a child. An unavailable snapshot never authorizes dropping a cached view.
function retireSessionViews(views,active,route,rows,remembered) {
  if (rows.some(r=>r.state==='offline')) return;
  const live = new Set(rows.map(r=>r.route_id));
  for (const [key,ctx] of views) {
    if (ctx===active || ctx.route!==route || !ctx.sessionRoute || live.has(ctx.sessionRoute)) continue;
    remembered.set(key,{session:ctx.view.navigation().selected,draftRoute:ctx.draftRoute || ctx.sessionRoute});
    views.delete(key);
    ctx.dispose();
  }
}

function installHistoryShortcuts(navigation) {
  const navigate = delta => {
    // Embedded Desktop settings stay open as a non-modal dialog even when hidden.
    // Only a real top-layer modal should block application navigation.
    if (document.querySelector('dialog:modal')) return;
    navigation.go(delta);
  };
  window.addEventListener('clat:navigate', event => {
    if (event.detail === -1 || event.detail === 1) navigate(event.detail);
  });
  document.addEventListener('keydown', event => {
    const mac = /Mac|iPhone|iPad/.test(navigator.platform || '');
    if (event.defaultPrevented || event.isComposing || event.altKey || event.shiftKey
      || (mac ? !event.metaKey || event.ctrlKey : !event.ctrlKey || event.metaKey)) return;
    const delta = event.code === 'BracketLeft' ? -1 : event.code === 'BracketRight' ? 1 : 0;
    if (!delta) return;
    // macOS native menu owns these accelerators, avoiding a second history step.
    if (window.__CLAT_NATIVE_FRAME__ === 'macos') return;
    event.preventDefault(); navigate(delta);
  });
}

/* One application document, lazy project views, and shared authenticated directory. */
function configureScrollbarRendering() {
  const root = document.documentElement;
  const webview = window.__CLAT_WEBVIEW__ || 'browser';
  const custom = webview === 'wkwebview' || webview === 'webkitgtk'
    || (webview === 'webview2' ? !CSS.supports('scrollbar-color', 'gray transparent')
      : CSS.supports('selector(::-webkit-scrollbar)'));
  root.dataset.webview = webview;
  root.dataset.scrollbars = custom ? 'custom' : 'standard';
  root.classList.add('auto-hide-scrollbars');
}

function scrollbarOwner(target) {
  if (target === document) return document.scrollingElement;
  for (let node = target instanceof Element ? target : target?.parentElement; node; node = node.parentElement) {
    const style = getComputedStyle(node);
    if ((node.scrollHeight > node.clientHeight + 1 && /auto|scroll|overlay/.test(style.overflowY))
        || (node.scrollWidth > node.clientWidth + 1 && /auto|scroll|overlay/.test(style.overflowX))) return node;
  }
  return null;
}

function nearScrollbarEdge(node, x, y) {
  const bounds = node.getBoundingClientRect();
  if (x < bounds.left || x > bounds.right || y < bounds.top || y > bounds.bottom) return false;
  return (node.scrollHeight > node.clientHeight + 1 && x >= bounds.right - 14)
    || (node.scrollWidth > node.clientWidth + 1 && y >= bounds.bottom - 14);
}

function installTransientScrollbars() {
  configureScrollbarRendering();
  const timers = new Map();
  let movement = null;
  const hide = node => {
    clearTimeout(timers.get(node)); timers.delete(node);
    node.removeAttribute('data-scrollbar-active');
    node.style.removeProperty('--clat-scrollbar-thumb');
  };
  const reveal = node => {
    if (!(node instanceof Element)) return;
    if (!node.hasAttribute('data-scrollbar-active')) {
      // Change the scroll owner's inherited paint value directly; every native
      // renderer sees the same state, without relying on pseudo-selector invalidation.
      node.style.setProperty('--clat-scrollbar-thumb', 'var(--line-strong)');
      node.setAttribute('data-scrollbar-active', '');
    }
    clearTimeout(timers.get(node));
    timers.set(node, setTimeout(() => hide(node), 1200));
  };
  const revealOwner = event => reveal(scrollbarOwner(event.target));
  const captured = { capture: true, passive: true };
  document.addEventListener('scroll', revealOwner, captured);
  document.addEventListener('wheel', revealOwner, captured);
  document.addEventListener('pointerover', event => {
    const node = scrollbarOwner(event.target);
    if (node && (!(event.relatedTarget instanceof Node) || !node.contains(event.relatedTarget))) reveal(node);
  }, captured);
  document.addEventListener('pointermove', event => {
    if (movement !== null) return;
    const { target, clientX, clientY } = event;
    movement = requestAnimationFrame(() => {
      movement = null;
      const node = scrollbarOwner(target);
      if (node && nearScrollbarEdge(node, clientX, clientY)) reveal(node);
    });
  }, captured);
  document.addEventListener('pointerdown', revealOwner, captured);
  document.addEventListener('focusin', revealOwner, captured);
  window.addEventListener('blur', () => { for (const node of timers.keys()) hide(node); });
  document.addEventListener('visibilitychange', () => {
    if (document.hidden) for (const node of timers.keys()) hide(node);
  });
}

(() => {
  'use strict';
  installTransientScrollbars();
  const views = new Map(), retired = new Map(), mounting = new Map();
  const viewport = document.getElementById('project-view');
  const template = document.getElementById('project-template');
  let directory = [], refreshPending = null, directoryEpoch = 0, navigation = 0, nativeLocked = false;
  const appHistory = createApplicationHistory();
  installHistoryShortcuts(appHistory);
  let watching = false, activity = new Map();
  const host = { active: null, watchSessions, open, openConversation, readSessions, setSessionPinned, refresh, render, changed, history: appHistory,
    previewSessions: projectId => hostRpc('workspace.session_preview',{projectId}),
    icon: name => host.active.view.icon(name),
    navigatePage: route => appHistory.push('#/' + route), navigationToken: () => navigation };
  const validWorkspace = route => /^(default|[a-f0-9-]{36})$/.test(route);
  const validRoute = route => /^(default|[a-f0-9-]{36})(?:\/session\/[a-f0-9-]{36})?$/.test(route);
  const currentRoute = () => {
    const params = new URLSearchParams(location.search);
    const project = params.get('workspace') ?? 'default';
    const child = params.get('sessionRoute');
    return child ? project + '/session/' + child : project;
  };
  host.currentRoute = currentRoute;
  const message = key => CLATI18n.msg('workbench.' + key);
  const blocked = () => nativeLocked || CLATWorkbenchState.snapshot().composing;
  host.sessionHover = installSessionHover(host, hostRpc);
  const tree = CLATProjectTree.create(host);
  host.organization=CLATProjectOrganization.create({request:hostRpc,refresh,icon:host.icon});
  const watchDirectory=createProjectDirectoryWatch(()=>refresh(true));

  function watchSessions(supported) {
    if (watching) return;
    watching = true;
    const read = async () => {
      if (supported) return (await hostRpc('workspace.session_activity')).projects;
      const route = host.active.route;
      const {routes} = await hostRpc('session.routes', {}, '/workspace/' + route);
      return {[route]:routes.map(r=>({route_id:r.route_id,session_id:r.session_id || r.bound_id,
        state:!r.active_run?'idle':r.approval_pending?'approval':r.question_pending?'question':'running'}))};
    };
    watchSessionActivity(read,(next,changed)=>{
      const previous = activity;
      activity = next;
      for (const route of changed) {
        const identities = map => (map.get(route) || []).map(r=>[r.session_id,r.state==='idle']);
        const rows = next.get(route) || [];
        if (!next.has(route) || rows.some(r=>r.state === 'offline')) continue;
        if (supported) retireSessionViews(views,host.active,route,rows,retired);
        if (JSON.stringify(identities(previous)) === JSON.stringify(identities(next))) continue;
        const view = (host.active.route === route ? host.active : views.get(route))?.view;
        if (view) void view.refreshSessions();
        else {
          const row = directory.find(r=>r.route_id===route);
          if (row && tree.state(row).expanded) void tree.load(row,true);
        }
      }
      render();
    },setTimeout);
  }

  function createApplicationHistory() {
    const id = globalThis.crypto?.randomUUID?.() || Date.now() + '-' + Math.random(), listeners = new Set();
    let index = 0, length = 1;
    const publish = () => { for (const listener of listeners) listener(); };
    const stamp = () => ({ ...history.state, clatNavigation: { id, index } });
    history.replaceState(stamp(), '', location.href);
    window.addEventListener('popstate', () => {
      const seat = history.state?.clatNavigation;
      if (seat?.id === id) index = seat.index;
      else { index = 0; length = 1; history.replaceState(stamp(), '', location.href); }
      publish();
    });
    return {
      canGo: delta => index + delta >= 0 && index + delta < length,
      go(delta) { if (!blocked() && this.canGo(delta)) history.go(delta); },
      push(url) {
        if (new URL(url, location.href).href === location.href) return;
        index += 1; length = index + 1;
        history.pushState(stamp(), '', url); publish();
      },
      subscribe: listener => { listeners.add(listener); return () => listeners.delete(listener); },
    };
  }

  function projectUrl(route, hash) {
    const target = new URL(location.href);
    // The Host rejects percent-encoded request targets, including encoded slashes.
    const [workspace, child] = route.split('/session/');
    if (workspace === 'default') target.searchParams.delete('workspace');
    else target.searchParams.set('workspace', workspace);
    if (child) target.searchParams.set('sessionRoute', child);
    else target.searchParams.delete('sessionRoute');
    target.hash = hash;
    return target.pathname + target.search + target.hash;
  }

  function retainActiveRoute() {
    const active = host.active;
    history.replaceState(history.state, '', projectUrl(active.viewKey,
      '#/' + (active.view?.route?.() || 'workbench')));
  }

  async function hostRpc(method, params = {}, prefix = '') {
    const response = await fetch(prefix + '/api/' + method, {
      method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(params),
    });
    const reply = await response.json().catch(() => null);
    if (!reply || typeof reply.ok !== 'boolean') throw CLATI18n.error(CLATI18n.msg('web.malformed_rpc_reply'));
    if (!reply.ok) throw CLATI18n.error(CLATI18n.view(() => CLATI18n.present(reply.error?.presentation,
      reply.error?.message || CLATI18n.msg('web.request_failed'))));
    return reply.value;
  }

  function create(route, draftRoute) {
    const root = document.createElement('div'); root.className = 'project-context';
    root.append(template.content.cloneNode(true));
    const [workspace,sessionRoute] = route.split('/session/');
    const context = CLATProjectContext.create(root, workspace, host);
    Object.assign(context,{sessionRoute,viewKey:route,draftRoute});
    views.set(route, context);
    host.active = context;
    viewport.replaceChildren(root);
    CLATI18n.hydrate(root);
    context.view = CLATProjectWorkbench(context);
    return context;
  }

  function activate(route, hash, push, draftRoute) {
    const previous = host.active;
    if (previous?.viewKey === route) return;
    if (previous) {
      previous.hash = '#/' + (previous.view?.route?.() || 'workbench');
      previous.view.deactivate();
    }
    let next = views.get(route);
    if (push) appHistory.push(projectUrl(route, hash || next?.hash || '#/workbench'));
    if (!next) next = create(route, draftRoute);
    else { host.active = next; viewport.replaceChildren(next.root); }
    next.view.activate();
    exposeTestPorts(next);
    window.dispatchEvent(new Event('clat:project-activated'));
    render();
  }

  // These internals exist only in Rust's test build; product ports stay scoped to the view.
  function exposeTestPorts(context) {
    for (const key of Object.keys(context.view.test || {})) {
      if (Object.getOwnPropertyDescriptor(window, key)?.configurable === false) continue;
      Object.defineProperty(window, key, { configurable: true,
        get: () => host.active.view.test[key],
        set: value => { host.active.view.test[key] = value; },
      });
    }
  }

  // A selection made in the preview joins the in-flight mount. Its navigation
  // token supersedes the project click without starting a second workspace.
  function mountProject(root, session = null) {
    if (!mounting.has(root)) {
      const request = hostRpc('workspace.open',{root,trust:false,...(session ? {session} : {})}).then(mounted=>{
        // Keep the preview on this same branch until workspace.directory and
        // the mounted session.list settle, even if the next view starts first.
        const row = directory.find(item=>item.root === root);
        if (row && !row.route_id && validWorkspace(mounted.id)) row.route_id = mounted.id;
        return mounted;
      }).finally(()=>mounting.delete(root));
      mounting.set(root,request);
    }
    return mounting.get(root);
  }

  async function open(row, { push = true, hash = null, expectedNavigation } = {}) {
    if (expectedNavigation !== undefined && expectedNavigation !== navigation) return;
    if (blocked()) return;
    const request = ++navigation;
    let route = row.route_id;
    if (!route) route = (await mountProject(row.root)).id;
    if (!validRoute(route)) throw CLATI18n.error(CLATI18n.msg('web.request_failed'));
    if (request !== navigation || nativeLocked) return;
    const old = retired.get(route);
    if (old) {
      const workspace = route.split('/')[0];
      const prefix = '/workspace/' + workspace;
      const main = old.session && await hostRpc('session.info',{},prefix);
      if (request !== navigation || blocked()) return;
      if (main && main.session_id === old.session) route = workspace;
      else {
        const fresh = await hostRpc('session.open',old.session ? {id:old.session} : {fresh:true},prefix);
        if (request !== navigation || blocked()) return;
        route = workspace + '/session/' + fresh.route_id;
        if (!validRoute(route)) throw CLATI18n.error(message('project_unopened'));
      }
      if (!push) history.replaceState(history.state,'',projectUrl(route,hash));
    }
    activate(route, hash, push, old?.draftRoute);
    const selected = host.active;
    void refresh().catch(() => {});
    if (request === navigation && !nativeLocked) return selected;
  }

  function workspaceRow(row) {
    if (!validRoute(row.route_id)) throw CLATI18n.error(message('project_unopened'));
    return {...row,route_id:row.route_id.split('/')[0]};
  }

  async function readSessions(row) {
    row = workspaceRow(row);
    return hostRpc('session.list', {sidebar:true}, '/workspace/' + row.route_id);
  }

  async function setSessionPinned(row, id, pinned) {
    if (nativeLocked || !validRoute(row.route_id)) return;
    row = workspaceRow(row);
    const view = views.get(row.route_id)?.view;
    if (view?.navigation().ready) await view.setSessionPinned(id, pinned);
    else {
      await hostRpc('session.organize', { id, pinned }, '/workspace/' + row.route_id);
      await tree.load(row, true);
    }
    const active = host.active;
    if (active?.sessionRoute && active.route === row.route_id) await active.view.refreshSessions();
  }

  async function openConversation(row, session, fresh, isolated = false) {
    if (blocked()) return;
    const finish = session && !fresh ? host.active?.view?.beginConversationOpen() : null;
    try {
      return await routeConversation(row, session, fresh, isolated);
    } finally {
      finish?.();
    }
  }

  async function routeConversation(row, session, fresh, isolated) {
    if (!row.route_id && row.root) {
      const token = ++navigation;
      const mounted = await mountProject(row.root, !fresh ? session : null);
      if (token !== navigation || blocked()) return;
      row = {...row,route_id:mounted.id};
    }
    row = workspaceRow(row);
    if (fresh !== 'acp' && validWorkspace(row.route_id)) {
      const token = ++navigation, prefix = '/workspace/' + row.route_id;
      const chat = {expectedNavigation:token,hash:'#/workbench'};
      const primary = views.get(row.route_id)?.view;
      if (!fresh && session && primary?.navigation()?.selected === session && !isolated) {
        return open(row,chat);
      }
      const running = primary?.summary()?.running ?? row.run_active;
      const supported = isolated || host.active?.sessionRoute || host.active?.parallelSessions;
      const routes = supported ? await hostRpc('session.routes',{},prefix) : null;
      if (token !== navigation || blocked()) return;
      const match = !fresh && session && routes?.routes.find(r=>r.session_id === session || r.bound_id === session);
      let next = match;
      if (!next && session && !fresh && (isolated || !primary)) {
        const info = await hostRpc('session.info',{},prefix);
        if (token !== navigation || blocked()) return;
        if (info.session_id === session) return open(row,chat);
      }
      const shared = routes?.primary_subscribers > (primary ? 1 : 0);
      if (!next && routes && (isolated || running || shared || routes.primary_running || host.active?.sessionRoute && row.route_id === host.active.route)
          && (isolated || fresh || session && primary?.navigation()?.selected !== session)) {
        next = await hostRpc('session.open',fresh ? {fresh:true} : {id:session},prefix);
        if (token !== navigation || blocked()) return;
      }
      if (next) return open({route_id:row.route_id+'/session/'+next.route_id},chat);
    }
    let target;
    if (row.route_id === host.active?.route && !host.active.sessionRoute) {
      if (blocked()) return;
      navigation++; target = host.active;
    } else target = await open(row);
    if (!target) return;
    const request = navigation;
    await target.view.navigateConversation({ session, fresh },
      () => target === host.active && request === navigation && !blocked());
  }

  async function refresh(force=false) {
    if (refreshPending&&!force) return refreshPending;
    const epoch=++directoryEpoch;
    const pending=(async()=>{
      const rows=(await hostRpc('workspace.directory')).projects;if(epoch!==directoryEpoch)return;
      directory=host.organization.accept(rows);render();watchDirectory.start();
      for(const view of views.values())view.view?.directoryChanged?.();
    })();refreshPending=pending;
    try{await pending;}finally{if(refreshPending===pending)refreshPending=null;}
  }

  function changed() {
    render();
    if (!directory.length) void refresh().catch(() => {});
  }

  function render() {
    if (host.active) tree.render(host.active, directory, projectSummaries(views,host.active,directory,activity));
    if (window.__TAURI__ && host.active?.view) {
      const nav=host.active.view.navigation(), root=host.active.view.summary().root;
      if (nav.ready && !nav.selected) {
        window.dispatchEvent(new CustomEvent('clat-desktop-conversation', {detail:null}));
        return;
      }
      const row=nav.items.find(row=>row.id===nav.selected);
      if(nav.ready&&root&&row)window.dispatchEvent(new CustomEvent('clat-desktop-conversation',{detail:{root,session:row.id,title:row.title||'',project_title:host.organization.get(root)?.title||''}}));
    }
  }

  window.addEventListener('clat-desktop-open-conversation',event=>{
    const {root,session}=event.detail||{};if(!window.__TAURI__||!root||!session)return;
    void openConversation({root},session,false).catch(error=>{
      CLATI18n.bind(host.active.root.querySelector('#project-directory-error'),'textContent',()=>error.message);
    });
  });

  window.addEventListener('popstate', () => {
    const route = currentRoute();
    if (route === host.active?.viewKey) return;
    if (blocked()) { retainActiveRoute(); return; }
    void open({ route_id: route }, { push: false, hash: location.hash }).catch(error => {
      retainActiveRoute();
      CLATI18n.bind(host.active.root.querySelector('#project-directory-error'), 'textContent', () => error.message);
    });
  });
  window.addEventListener('clat-desktop-install-lock', event => {
    if (!window.__TAURI__) return;
    queueMicrotask(() => { nativeLocked = !event.defaultPrevented; });
  });
  window.addEventListener('clat-desktop-install-unlock', () => { nativeLocked = false; });
  window.addEventListener('clat:job-change', () => void refresh(true).catch(() => {}));
  const first = create(validRoute(currentRoute()) ? currentRoute() : 'invalid');
  exposeTestPorts(first);
  CLATI18n.onChange(render);
})();
