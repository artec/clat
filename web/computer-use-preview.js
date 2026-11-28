/* Native Desktop owns screenshot access. The workbench only presents a frame
   for the current conversation while its Computer Use activity is visible. */
let syncComputerUsePreview = () => {};

function installComputerUsePreview() {
  const invoke = globalThis.__TAURI__?.core?.invoke;
  if (typeof invoke !== 'function') return;
  const page = document.getElementById('conversation-page');
  const card = el('figure', 'computer-use-preview');
  const image = el('img');
  const caption = el('figcaption');
  const label = el('span', '', () => CLATI18n.msg('cua_settings.preview_sharing'));
  const stop = el('button', 'secondary', () => CLATI18n.msg('cua_settings.preview_stop'));
  stop.type = 'button';
  caption.append(svgIcon('monitor-pointer'), label, stop);
  image.alt = '';
  card.hidden = true;
  card.append(image, caption);
  page.querySelector('.conversation').append(card);

  let granted = false, dismissed;
  const eligible = () => {
    const project = state.workbench?.project?.root, session = state.sessionId;
    if (!granted || !state.connected || !state.runActive || state.switching || !project || !session
        || page.hidden || page.classList.contains('hidden') || page.inert || document.hidden || !context.isActive()) return null;
    const key = JSON.stringify([project, session, state.selectionGeneration, state.turnRevision]);
    return dismissed === key ? null : { project, session, key };
  };
  const preview = createComputerUsePreview({
    eligible,
    makeViewer: () => crypto.randomUUID(),
    read: request => invoke('desktop_computer_use_preview', { request }),
    show(jpeg) {
      const bytes = Uint8Array.from(atob(jpeg), ch => ch.charCodeAt(0));
      const url = URL.createObjectURL(new Blob([bytes], { type: 'image/jpeg' }));
      const previous = image.getAttribute('src');
      image.src = url;
      if (previous) URL.revokeObjectURL(previous);
      card.hidden = false;
    },
    clear() {
      card.hidden = true;
      if (image.hasAttribute('src')) URL.revokeObjectURL(image.src);
      image.removeAttribute('src');
    },
  });
  syncComputerUsePreview = preview.sync;
  stop.onclick = () => {
    dismissed = eligible()?.key;
    preview.sync(true);
  };

  const update = () => syncComputerUsePreview();
  let accessRequest = 0;
  async function updateAccess() {
    const request = ++accessRequest;
    const status = await invoke('desktop_computer_use_preview', { request: { action: 'status' } }).catch(() => null);
    if (request !== accessRequest) return;
    granted = status?.status === 'granted';
    update();
  }
  for (const event of ['clat:workbench-updated', 'clat:activated']) {
    window.addEventListener(event, update);
  }
  for (const event of ['focus', 'clat:computer-use-preview-access']) {
    window.addEventListener(event, () => void updateAccess());
  }
  window.addEventListener('clat:activated', () => void updateAccess());
  window.addEventListener('clat:development-deactivated', () => queueMicrotask(update));
  document.addEventListener('visibilitychange', update);
  void updateAccess();
  new MutationObserver(update).observe(page, { attributes: true, attributeFilter: ['class', 'hidden', 'inert'] });
}

function createComputerUsePreview({ eligible, makeViewer, read, show, clear }) {
  let key, viewer, timer, expires, pending = false, serial = null, cancelled;
  function resetFrame() {
    clearTimeout(expires);
    serial = null;
    clear();
  }

  async function next(scope, owner) {
    timer = undefined;
    if (owner !== viewer || eligible()?.key !== scope.key) { sync(); return; }
    pending = true;
    const started = performance.now();
    try {
      const frame = await read({
        action: 'frame', viewer: owner, project: scope.project, session: scope.session, previous: serial,
      });
      if (owner !== viewer || eligible()?.key !== scope.key) return;
      const remaining = frame?.validMs - (performance.now() - started);
      if (!frame?.serial || !(remaining > 0)) resetFrame();
      else {
        if (frame.jpeg && frame.serial !== serial) {
          show(frame.jpeg);
          serial = frame.serial;
        }
        clearTimeout(expires);
        expires = setTimeout(resetFrame, remaining);
      }
    } catch {
      if (owner === viewer) resetFrame();
    } finally {
      pending = false;
      if (owner === viewer && eligible()?.key === scope.key) {
        timer = setTimeout(() => next(scope, owner), serial === null ? 180 : 50);
      } else {
        if (cancelled?.viewer === owner) {
          void read(cancelled).catch(() => {});
          cancelled = undefined;
        }
        sync();
      }
    }
  }

  function sync(dismiss = false) {
    const scope = eligible();
    if (scope?.key !== key || dismiss) {
      const old = viewer;
      key = scope?.key;
      viewer = scope ? makeViewer() : undefined;
      clearTimeout(timer);
      timer = undefined;
      resetFrame();
      if (old) {
        const request = { action: 'stop', viewer: old, dismiss };
        if (pending && !cancelled) cancelled = request;
        void read(request).catch(() => {});
      }
    }
    if (!scope || pending || timer !== undefined) return;
    void next(scope, viewer);
  }
  return { sync };
}

function installComputerUsePreviewAccess(section, active) {
  const invoke = globalThis.__TAURI__?.core?.invoke;
  if (typeof invoke !== 'function') return;
  const text = key => CLATI18n.msg('cua_settings.' + key);
  const card = settingsGroup(section, () => text('preview'));
  const group = card.parentElement;
  group.hidden = true;
  const copy = el('span', 'settings-row-copy');
  const status = el('strong');
  const hint = el('small', '', () => text('preview_hint'));
  copy.append(status, hint);
  const button = el('button', 'secondary', () => text('preview_request'));
  button.type = 'button';
  button.dataset.action = 'request-screen-recording';
  const row = el('div', 'settings-row');
  row.append(copy, button);
  card.append(row);

  async function update(action) {
    if (!active()) return;
    try {
      const result = await invoke('desktop_computer_use_preview', { request: { action } });
      if (!active()) return;
      group.hidden = !['granted', 'permission_required'].includes(result?.status);
      button.hidden = result?.status === 'granted';
      CLATI18n.bind(status, 'textContent', () => text(button.hidden ? 'preview_granted' : 'preview_permission'));
      if (action === 'request_access') window.dispatchEvent(new Event('clat:computer-use-preview-access'));
    } catch {
      group.hidden = true;
    }
  }
  button.onclick = async () => {
    button.disabled = true;
    try { await update('request_access'); }
    finally { button.disabled = false; }
  };
  const dialog = dom['settings-dialog'];
  dialog.addEventListener('clat:page-enter', () => void update('status'));
  dialog.addEventListener('clat:computer-use-settings', () => void update('status'));
  window.addEventListener('focus', () => void update('status'));
}
