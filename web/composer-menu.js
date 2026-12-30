// Desktop-only composer edit menu. The native WebView menu stays suppressed.
let composerEditMenu = null;
let composerEditRange = null;
let composerEditCloser = null;

function composerEditDesktop() {
  return Boolean(window.__TAURI__ && dom.prompt);
}
function composerEditCanOpen() {
  return composerEditDesktop() && !dom.prompt.disabled;
}
function composerEditCanMutate() {
  return composerEditCanOpen() && !dom.prompt.readOnly;
}
function composerEditSelection() {
  return {
    start: dom.prompt.selectionStart ?? 0,
    end: dom.prompt.selectionEnd ?? 0,
  };
}
function composerEditHasSelection(range = composerEditRange || composerEditSelection()) {
  return range.end > range.start;
}
function closeComposerEditMenu() {
  composerEditCloser?.abort();
  composerEditCloser = null;
  composerEditMenu?.remove();
  composerEditMenu = null;
}
function restoreComposerEditRange() {
  const range = composerEditRange || composerEditSelection();
  dom.prompt.focus({ preventScroll: true });
  dom.prompt.setSelectionRange(range.start, range.end);
  return range;
}
function replaceComposerEditRange(text, range) {
  restoreComposerEditRange();
  dom.prompt.setRangeText(text, range.start, range.end, 'end');
  composerEditRange = composerEditSelection();
  dom.prompt.dispatchEvent(new Event('input', { bubbles: true }));
}
async function readComposerClipboard() {
  const files = [];
  let text = '';
  if (navigator.clipboard?.read) {
    try {
      for (const item of await navigator.clipboard.read()) {
        const imageType = item.types.find(type => type.startsWith('image/'));
        if (imageType) {
          const blob = await item.getType(imageType);
          files.push(new File([blob], 'clipboard.png', { type: blob.type || imageType }));
        }
        if (!text && item.types.includes('text/plain'))
          text = await (await item.getType('text/plain')).text();
      }
      return { files, text };
    } catch (_) { /* Fall through to text-only clipboard reads. */ }
  }
  if (!navigator.clipboard?.readText) throw CLATI18n.error(CLATI18n.msg('web.paste_failed'));
  return { files, text: await navigator.clipboard.readText() };
}
async function pasteComposerEditClipboard() {
  if (!composerEditCanMutate()) return;
  const range = restoreComposerEditRange();
  const payload = await readComposerClipboard();
  if (payload.files.length) {
    await acceptComposerPasteFiles(payload.files);
    return;
  }
  if (payload.text) replaceComposerEditRange(payload.text, range);
}
async function copyComposerEditSelection() {
  const range = restoreComposerEditRange();
  const text = dom.prompt.value.slice(range.start, range.end);
  if (!text) return;
  if (!navigator.clipboard?.writeText) throw CLATI18n.error(CLATI18n.msg('web.copy_failed'));
  await navigator.clipboard.writeText(text);
}
async function cutComposerEditSelection() {
  if (!composerEditCanMutate()) return;
  const range = restoreComposerEditRange();
  await copyComposerEditSelection();
  replaceComposerEditRange('', range);
}
function selectAllComposerEdit() {
  restoreComposerEditRange();
  dom.prompt.select();
  composerEditRange = composerEditSelection();
}
function composerEditActions() {
  const selected = composerEditHasSelection();
  const mutable = composerEditCanMutate();
  return [
    ['cut', 'cut', 'web.cut', () => cutComposerEditSelection(), !mutable || !selected],
    ['copy', 'copy', 'web.copy', () => copyComposerEditSelection(), !selected],
    ['paste', 'paste', 'web.paste', () => pasteComposerEditClipboard(), !mutable],
    ['select-all', 'select-all', 'web.select_all', () => selectAllComposerEdit(), !dom.prompt.value],
  ];
}
function openComposerEditMenu(x, y) {
  if (!composerEditCanOpen()) return;
  closeComposerEditMenu();
  closeSessionMenu();
  window.dispatchEvent(new Event('clat:editor-menu-close'));
  composerEditRange = composerEditSelection();
  const menu = el('div', 'session-context-menu');
  menu.dataset.composerEditMenu = 'true';
  menu.setAttribute('role', 'menu');
  CLATI18n.attribute(menu, 'aria-label', () => CLATI18n.msg('web.composer_edit_menu'));
  for (const [action, icon, key, run, disabled] of composerEditActions()) {
    const button = el('button');
    button.type = 'button';
    button.dataset.action = action;
    button.setAttribute('role', 'menuitem');
    button.append(svgIcon(icon), el('span', '', () => CLATI18n.msg(key)));
    button.disabled = disabled;
    button.addEventListener('click', async () => {
      closeComposerEditMenu();
      try { await run(); }
      catch (error) { updateRunState(error.message || CLATI18n.msg('web.paste_failed')); }
      dom.prompt.focus({ preventScroll: true });
    });
    menu.append(button);
  }
  const listeners = new AbortController();
  composerEditCloser = listeners;
  document.addEventListener('pointerdown', event => {
    if (!menu.contains(event.target)) closeComposerEditMenu();
  }, { signal: listeners.signal });
  window.addEventListener('resize', closeComposerEditMenu, { signal: listeners.signal });
  menu.addEventListener('keydown', event => {
    const buttons = [...menu.querySelectorAll('button:not(:disabled)')];
    const index = buttons.indexOf(document.activeElement);
    if (event.key === 'Escape' || event.key === 'Tab') {
      closeComposerEditMenu();
      if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); }
      dom.prompt.focus({ preventScroll: true });
    } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      buttons[(index + (event.key === 'ArrowDown' ? 1 : buttons.length - 1)) % buttons.length]?.focus();
    }
  });
  document.body.append(menu);
  composerEditMenu = menu;
  positionSessionMenu(menu, x, y, dom.prompt);
  menu.querySelector('button:not(:disabled)')?.focus();
}
function installComposerEditMenu() {
  if (!composerEditDesktop() || installComposerEditMenu.prompt === dom.prompt) return;
  installComposerEditMenu.prompt = dom.prompt;
  dom.prompt.addEventListener('contextmenu', event => {
    if (!composerEditCanOpen()) return;
    event.preventDefault();
    openComposerEditMenu(event.clientX, event.clientY);
  });
  dom.prompt.addEventListener('keydown', event => {
    if (event.key !== 'ContextMenu' && !(event.shiftKey && event.key === 'F10')) return;
    if (!composerEditCanOpen()) return;
    event.preventDefault();
    const bounds = dom.prompt.getBoundingClientRect();
    openComposerEditMenu(bounds.left, bounds.bottom);
  });
}
