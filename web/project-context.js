/* Project-local DOM and event ports. RPCs and async closures never change owner. */
(() => {
  'use strict';
  function createProjectContext(root, route, host) {
    const localEvents = new EventTarget();
    const context = { root, route, isActive: () => host.active === context };
    const disposers = new Set(), intervals = new Set();
    function listen(target,type,handler,options) {
      target.addEventListener(type,handler,options);
      disposers.add(()=>target.removeEventListener(type,handler,options));
    }
    function subscribe(register,fn) {
      const off = register(fn);
      disposers.add(off);
      return () => { disposers.delete(off); off(); };
    }
    const documentPort = {
      body: root,
      documentElement: document.documentElement,
      getElementById: id => root.querySelector('#' + CSS.escape(id)),
      querySelector: selector => root.querySelector(selector),
      querySelectorAll: selector => root.querySelectorAll(selector),
      createElement: document.createElement.bind(document),
      createElementNS: document.createElementNS.bind(document),
      createTextNode: document.createTextNode.bind(document),
      createDocumentFragment: document.createDocumentFragment.bind(document),
      hasFocus: () => context.isActive() && document.hasFocus(),
      get hidden() { return document.hidden; },
      get activeElement() { return context.isActive() ? document.activeElement : null; },
      addEventListener(type, handler, options) {
        listen(document,type, event => { if (context.isActive()) handler(event); }, options);
      },
    };
    const windowPort = {
      get innerWidth() { return window.innerWidth; },
      get __TAURI__() { return window.__TAURI__; },
      get refreshDesktopAccessibility() {
        if (!context.isActive() || typeof window.CLATDesktop?.refreshAccessibility !== 'function') return undefined;
        return () => {
          if (!context.isActive()) throw CLATI18n.msg('cua_settings.restart_unavailable');
          return window.CLATDesktop.refreshAccessibility();
        };
      },
      getComputedStyle: window.getComputedStyle.bind(window),
      getSelection: () => context.isActive() ? window.getSelection() : null,
      setTimeout: window.setTimeout.bind(window),
      focus: () => { void host.open({ route_id: context.viewKey || route }).catch(() => {}); window.focus(); },
      addEventListener(type, handler, options) {
        if (type.startsWith('clat:')) localEvents.addEventListener(type, handler, options);
        else listen(window,type, event => {
          if (type === 'popstate' && host.currentRoute() !== (context.viewKey || route)) return;
          if (type.startsWith('clat-desktop-install-') || context.isActive()) handler(event);
        }, options);
      },
      dispatchEvent(event) {
        if (!event.type.startsWith('clat:')) return window.dispatchEvent(event);
        const result = localEvents.dispatchEvent(event);
        if (event.type === 'clat:workbench-updated') host.changed();
        // Job notices originate from the Host even when their parent Agent Run
        // has already ended. Refresh the read-only global directory projection.
        if (event.type === 'clat:job-change') void host.refresh(true).catch(() => {});
        return result;
      },
    };
    Object.assign(context, {
      document: documentPort, window: windowPort,
      navigationToken: () => host.navigationToken(),
      history: {...host.history,subscribe:fn=>subscribe(host.history.subscribe,fn)},
      CLATI18n: Object.create(CLATI18n,{onChange:{value:fn=>subscribe(CLATI18n.onChange,fn)}}),
      setInterval(fn,ms,...args) {
        const id = window.setInterval(fn,ms,...args);
        intervals.add(id);
        return id;
      },
      clearInterval(id) { intervals.delete(id); window.clearInterval(id); },
      dispose() {
        context.view?.dispose?.();
        for (const off of disposers) off();
        for (const id of intervals) window.clearInterval(id);
        disposers.clear();
        intervals.clear();
      },
      organization: host.organization,
      navigatePage: route => host.navigatePage(route),
      openProject: (row, options) => host.open(row, options),
      openConversation: (session, fresh, workspace = route, isolated = false) => host.openConversation({route_id:workspace}, session, fresh, isolated),
      watchSessions: supported => host.watchSessions(supported),
      refreshDirectory: () => host.refresh(),
      renderDirectory: () => host.render(),
      changed: () => host.changed(),
    });
    return context;
  }
  globalThis.CLATProjectContext = Object.freeze({ create: createProjectContext });
})();
