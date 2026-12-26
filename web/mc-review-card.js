/* B3 · 工作成果摘要卡片（UI-1）：展示摘要与可用操作，仅向外发出 review 意图。 */
function createMcReviewCard(root, options) {
  const bind = options && typeof options.bind === 'function' ? options.bind : () => () => {};
  const emit = options && typeof options.emit === 'function' ? options.emit : () => {};
  const doc = root && root.ownerDocument;
  if (!doc) {
    return { update() {}, destroy() {} };
  }

  const ALLOWED_ACTIONS = new Set(['diff', 'directory', 'branch', 'bringBack', 'cleanup']);
  const ACTION_TONE = Object.freeze({
    diff: 'view',
    directory: 'view',
    branch: 'change',
    bringBack: 'change',
    cleanup: 'danger',
  });
  const instanceId = 'mc-rc-' + Math.random().toString(36).slice(2, 10);
  const nonEmptyString = value => typeof value === 'string' && value.trim().length > 0;

  function createDisposerGroup() {
    let list = [];
    return {
      bind(node, prop, label) {
        const dispose = bind(node, prop, label);
        if (typeof dispose === 'function') list.push(dispose);
      },
      clear() {
        const pending = list;
        list = [];
        for (const dispose of pending) {
          try { dispose(); } catch { /* 保持释放幂等 */ }
        }
      },
    };
  }

  function makeEl(tag, className) {
    const node = doc.createElement(tag);
    if (className) node.className = className;
    return node;
  }

  function analyzeActions(rawActions) {
    if (!Array.isArray(rawActions)) return { items: [], counts: new Map() };
    const counts = new Map();
    const items = [];
    for (const item of rawActions) {
      if (!item || typeof item !== 'object' || !nonEmptyString(item.id)) continue;
      counts.set(item.id, (counts.get(item.id) || 0) + 1);
      if (!ALLOWED_ACTIONS.has(item.id)) continue;
      items.push(item);
    }
    return { items, counts };
  }

  const container = makeEl('div', 'mc-review-card');
  const headerEl = makeEl('div', 'mc-review-card__header');
  const titleEl = makeEl('p', 'mc-review-card__title');
  const workspaceEl = makeEl('span', 'mc-review-card__workspace');
  headerEl.append(titleEl, workspaceEl);

  const summaryEl = makeEl('p', 'mc-review-card__summary');
  const validationEl = makeEl('p', 'mc-review-card__validation');
  const noticeEl = makeEl('p', 'mc-review-card__notice');
  const actionsEl = makeEl('div', 'mc-review-card__actions');

  container.append(headerEl, summaryEl, validationEl, noticeEl, actionsEl);
  root.append(container);

  const metaBindings = createDisposerGroup();
  const actionRecords = new Map(); // id -> { itemEl, button, hint, bindings, clickHandler, keyHandler, suppressClick }

  let destroyed = false;
  let versionToken = 0;
  let currentModel = null;
  let currentActions = [];
  let currentCounts = new Map();

  const scheduleReset = fn => Promise.resolve().then(fn);
  function disposeActionRecord(rec) {
    rec.bindings.clear();
    if (rec.clickHandler) rec.button.removeEventListener('click', rec.clickHandler);
    if (rec.keyHandler) rec.button.removeEventListener('keydown', rec.keyHandler);
    if (rec.itemEl.parentNode) rec.itemEl.parentNode.removeChild(rec.itemEl);
  }

  function clearAllActions() {
    for (const rec of actionRecords.values()) disposeActionRecord(rec);
    actionRecords.clear();
  }

  function isActionAllowed(model, expectedToken, id, expectedBtn) {
    if (destroyed || !currentModel || expectedToken !== versionToken) return false;
    if (currentModel !== model) return false;
    if (currentModel.version !== 1 || currentModel.busy === true) return false;
    if (!nonEmptyString(currentModel.subject) || !nonEmptyString(currentModel.revision)) return false;
    if (!ALLOWED_ACTIONS.has(id) || currentCounts.get(id) !== 1) return false;
    const rec = actionRecords.get(id);
    if (!rec || (expectedBtn && rec.button !== expectedBtn)) return false;
    const entry = currentActions.find(item => item.id === id);
    return Boolean(entry && entry.enabled === true);
  }

  function fireReview(model, expectedToken, id, expectedBtn) {
    if (!isActionAllowed(model, expectedToken, id, expectedBtn)) return;
    emit({
      kind: 'review',
      subject: model.subject,
      revision: model.revision,
      id,
    });
  }

  function bindOptionalText(node, value) {
    if (value !== undefined && value !== null) {
      node.hidden = false;
      metaBindings.bind(node, 'textContent', value);
      return true;
    }
    node.textContent = '';
    node.hidden = true;
    return false;
  }

  function clearInvalid() {
    currentModel = null;
    currentActions = [];
    currentCounts = new Map();
    metaBindings.clear();
    clearAllActions();
    container.hidden = true;
    container.setAttribute('data-busy', 'false');
    headerEl.hidden = true;
    titleEl.textContent = '';
    titleEl.hidden = true;
    workspaceEl.textContent = '';
    workspaceEl.hidden = true;
    summaryEl.textContent = '';
    summaryEl.hidden = true;
    validationEl.textContent = '';
    validationEl.hidden = true;
    noticeEl.textContent = '';
    noticeEl.hidden = true;
    actionsEl.hidden = true;
  }

  function syncActions(model, items, counts, token) {
    const keptIds = new Set();
    for (const action of items) {
      if (counts.get(action.id) !== 1) continue;
      keptIds.add(action.id);
      let rec = actionRecords.get(action.id);
      if (!rec) {
        const itemEl = makeEl('div', 'mc-review-card__action-item');
        const button = makeEl('button', 'mc-review-card__action');
        button.type = 'button';
        const hint = makeEl('span', 'mc-review-card__hint');
        hint.id = instanceId + '-hint-' + Math.random().toString(36).slice(2, 8);
        itemEl.append(button, hint);
        rec = {
          itemEl, button, hint,
          bindings: createDisposerGroup(),
          clickHandler: null,
          keyHandler: null,
          suppressClick: false,
        };
        actionRecords.set(action.id, rec);
      } else {
        if (rec.clickHandler) rec.button.removeEventListener('click', rec.clickHandler);
        if (rec.keyHandler) rec.button.removeEventListener('keydown', rec.keyHandler);
      }

      const tone = ACTION_TONE[action.id] || 'view';
      const enabled = model.busy !== true && action.enabled === true;
      rec.itemEl.setAttribute('data-tone', tone);
      rec.button.setAttribute('data-tone', tone);
      rec.button.disabled = !enabled;
      if (enabled) rec.button.removeAttribute('aria-disabled');
      else rec.button.setAttribute('aria-disabled', 'true');

      rec.bindings.clear();
      if (action.label !== undefined && action.label !== null) {
        rec.bindings.bind(rec.button, 'textContent', action.label);
      } else {
        rec.button.textContent = '';
      }
      if (action.hint !== undefined && action.hint !== null) {
        rec.hint.hidden = false;
        rec.bindings.bind(rec.hint, 'textContent', action.hint);
        rec.button.setAttribute('aria-describedby', rec.hint.id);
      } else {
        rec.hint.textContent = '';
        rec.hint.hidden = true;
        rec.button.removeAttribute('aria-describedby');
      }

      const actionId = action.id;
      const btn = rec.button;
      rec.clickHandler = () => {
        if (rec.suppressClick) {
          rec.suppressClick = false;
          return;
        }
        fireReview(model, token, actionId, btn);
      };
      rec.keyHandler = event => {
        if (event.key !== 'Enter' && event.key !== ' ') return;
        if (event.repeat) {
          event.preventDefault();
          return;
        }
        event.preventDefault();
        rec.suppressClick = true;
        scheduleReset(() => { rec.suppressClick = false; });
        fireReview(model, token, actionId, btn);
      };
      btn.addEventListener('click', rec.clickHandler);
      btn.addEventListener('keydown', rec.keyHandler);

      if (rec.itemEl.parentNode !== actionsEl) {
        actionsEl.append(rec.itemEl);
      }
    }

    // 先移除失效节点，再按传入顺序原地对齐，避免错位重排。
    for (const [id, rec] of [...actionRecords.entries()]) {
      if (!keptIds.has(id)) {
        disposeActionRecord(rec);
        actionRecords.delete(id);
      }
    }

    const ordered = items.filter(item => keptIds.has(item.id)).map(item => actionRecords.get(item.id).itemEl);
    for (let i = 0; i < ordered.length; i += 1) {
      if (actionsEl.children[i] !== ordered[i]) {
        if (typeof actionsEl.insertBefore === 'function') {
          actionsEl.insertBefore(ordered[i], actionsEl.children[i] || null);
        } else {
          for (let j = i; j < ordered.length; j += 1) actionsEl.append(ordered[j]);
          break;
        }
      }
    }

    actionsEl.hidden = keptIds.size === 0;
  }

  function update(model) {
    if (destroyed) return;
    versionToken += 1;
    const token = versionToken;

    if (
      !model ||
      typeof model !== 'object' ||
      model.version !== 1 ||
      !nonEmptyString(model.subject) ||
      !nonEmptyString(model.revision)
    ) {
      clearInvalid();
      return;
    }

    const previousSubject = currentModel ? currentModel.subject : null;
    currentModel = model;
    if (previousSubject !== model.subject) {
      clearAllActions();
    }

    container.hidden = false;
    container.setAttribute('data-busy', model.busy === true ? 'true' : 'false');
    metaBindings.clear();

    const hasTitle = bindOptionalText(titleEl, model.title);
    const hasWorkspace = nonEmptyString(model.workspace);
    if (hasWorkspace) {
      workspaceEl.textContent = model.workspace;
      workspaceEl.hidden = false;
    } else {
      workspaceEl.textContent = '';
      workspaceEl.hidden = true;
    }
    headerEl.hidden = !hasTitle && !hasWorkspace;

    bindOptionalText(summaryEl, model.summary);
    bindOptionalText(validationEl, model.validation);
    bindOptionalText(noticeEl, model.notice);

    const { items, counts } = analyzeActions(model.actions);
    const uniqueItems = items.filter(item => counts.get(item.id) === 1);
    currentActions = uniqueItems;
    currentCounts = counts;
    syncActions(model, uniqueItems, counts, token);
  }

  function destroy() {
    if (destroyed) return;
    destroyed = true;
    versionToken += 1;
    currentModel = null;
    currentActions = [];
    currentCounts = new Map();
    metaBindings.clear();
    clearAllActions();
    if (container.parentNode) container.parentNode.removeChild(container);
  }

  clearInvalid();
  return { update, destroy };
}
