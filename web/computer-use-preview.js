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
  caption.append(svgIcon('monitor-pointer'), el('span', '', () => CLATI18n.msg('cua_settings.preview')));
  image.alt = '';
  card.hidden = true;
  card.append(image, caption);
  page.querySelector('.conversation').append(card);

  let granted = false;
  const eligible = () => {
    const project = state.workbench?.project?.root, session = state.sessionId;
    if (!granted || !state.connected || !state.runActive || state.switching || !project || !session
        || page.hidden || page.classList.contains('hidden') || page.inert || document.hidden || !context.isActive()) return null;
    return { project, session, key: JSON.stringify([project, session, state.selectionGeneration, state.turnRevision]) };
  };
  syncComputerUsePreview = createComputerUsePreview({
    eligible,
    read: request => invoke('desktop_computer_use_preview', { request }),
    show(jpeg) {
      const bytes = Uint8Array.from(atob(jpeg), ch => ch.charCodeAt(0));
      const url = URL.createObjectURL(new Blob([bytes], { type: 'image/jpeg' }));
      image.src = url;
      card.hidden = false;
    },
    clear() {
      card.hidden = true;
      if (image.hasAttribute('src')) URL.revokeObjectURL(image.src);
      image.removeAttribute('src');
    },
  });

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

function createComputerUsePreview({ eligible, read, show, clear }) {
  let key, generation = 0, timer, expires, pending = false, operation = null;
  function resetFrame() {
    clearTimeout(expires);
    operation = null;
    clear();
  }

  async function next(scope, version) {
    timer = undefined;
    if (version !== generation || eligible()?.key !== scope.key) { sync(); return; }
    pending = true;
    const started = performance.now();
    try {
      const frame = await read({
        action: 'frame', project: scope.project, session: scope.session, previous: operation,
      });
      if (version !== generation || eligible()?.key !== scope.key) return;
      if (!frame || !frame.operation) resetFrame();
      else if (frame.operation !== operation) {
        resetFrame();
        if (frame.jpeg) show(frame.jpeg);
        operation = frame.operation;
      }
      if (operation) {
        // A stalled native request cannot leave an old frame on screen.
        clearTimeout(expires);
        const ttl = typeof frame.recentMs === 'number'
          ? Math.max(0, frame.recentMs - (performance.now() - started)) : 1300;
        if (ttl) expires = setTimeout(resetFrame, ttl);
        else resetFrame();
      }
    } catch {
      if (version === generation) resetFrame();
    } finally {
      pending = false;
      if (version === generation && eligible()?.key === scope.key) timer = setTimeout(() => next(scope, version), 350);
      else sync();
    }
  }

  function sync() {
    const scope = eligible();
    if (scope?.key !== key) {
      key = scope?.key;
      generation++;
      clearTimeout(timer);
      timer = undefined;
      resetFrame();
    }
    if (!scope || pending || timer !== undefined) return;
    void next(scope, generation);
  }
  return sync;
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
