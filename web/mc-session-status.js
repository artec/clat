/* B1 · 会话行状态（UI-1）：工作区短标识、非纯颜色状态标记与可选待处理导航。 */
function createMcSessionStatus(root, options) {
  const bind = options && typeof options.bind === 'function' ? options.bind : () => () => {};
  const emit = options && typeof options.emit === 'function' ? options.emit : () => {};
  const doc = root && root.ownerDocument;
  if (!doc) {
    return { update() {}, destroy() {} };
  }

  const STATE_GLYPHS = Object.freeze({
    idle: '○',
    starting: '◔',
    running: '●',
    approval: '◆',
    question: '?',
    stopping: '■',
    completed: '✓',
    failed: '✕',
    offline: '◌',
  });

  const hasOwn = (obj, key) => Object.prototype.hasOwnProperty.call(obj, key);
  const nonEmptyString = value => typeof value === 'string' && value.trim().length > 0;
  const isKnownState = state => typeof state === 'string' && hasOwn(STATE_GLYPHS, state);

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
          try { dispose(); } catch { /* 释放阶段保持幂等，不阻断其余清理 */ }
        }
      },
    };
  }

  function makeEl(tag, className) {
    const node = doc.createElement(tag);
    if (className) node.className = className;
    return node;
  }

  function findUniqueAction(actions, targetId) {
    if (!Array.isArray(actions)) return null;
    const counts = new Map();
    let matched = null;
    for (const item of actions) {
      if (!item || typeof item !== 'object' || !nonEmptyString(item.id)) continue;
      counts.set(item.id, (counts.get(item.id) || 0) + 1);
      if (item.id === targetId) matched = item;
    }
    if (!matched || counts.get(targetId) !== 1) return null;
    return matched;
  }

  const container = makeEl('span', 'mc-session-status');
  const glyphEl = makeEl('span', 'mc-session-status__glyph');
  glyphEl.setAttribute('aria-hidden', 'true');
  const workspaceEl = makeEl('span', 'mc-session-status__workspace');
  const statusEl = makeEl('span', 'mc-session-status__text');
  const srEl = makeEl('span', 'mc-session-status__sr');
  container.append(glyphEl, workspaceEl, statusEl, srEl);
  root.append(container);

  const metaBindings = createDisposerGroup();
  const actionBindings = createDisposerGroup();

  let destroyed = false;
  let versionToken = 0;
  let currentModel = null;
  let actionBtn = null;
  let actionClickHandler = null;
  let actionKeyHandler = null;
  let suppressClickOnce = false;

  const scheduleReset = fn => Promise.resolve().then(fn);
  const removeActionButton = () => {
    actionBindings.clear();
    if (actionBtn) {
      if (actionClickHandler) actionBtn.removeEventListener('click', actionClickHandler);
      if (actionKeyHandler) actionBtn.removeEventListener('keydown', actionKeyHandler);
      if (actionBtn.parentNode) actionBtn.parentNode.removeChild(actionBtn);
    }
    actionBtn = null;
    actionClickHandler = null;
    actionKeyHandler = null;
    suppressClickOnce = false;
  };

  function isActionAllowed(model, expectedToken, expectedBtn) {
    if (destroyed || !currentModel || expectedToken !== versionToken) return false;
    if (expectedBtn && expectedBtn !== actionBtn) return false;
    if (currentModel !== model) return false;
    if (currentModel.version !== 1 || currentModel.busy === true) return false;
    if (!nonEmptyString(currentModel.subject) || !nonEmptyString(currentModel.revision)) return false;
    if (!isKnownState(currentModel.state)) return false;
    const open = findUniqueAction(currentModel.actions, 'open');
    return Boolean(open && open.enabled === true);
  }

  function fireAction(model, expectedToken, expectedBtn) {
    if (!isActionAllowed(model, expectedToken, expectedBtn)) return;
    emit({
      kind: 'attention',
      subject: model.subject,
      revision: model.revision,
      id: 'open',
    });
  }

  function ensureActionButton(model, openAction, token) {
    const labelChanged = !actionBtn;
    if (!actionBtn) {
      actionBtn = makeEl('button', 'mc-session-status__action');
      actionBtn.type = 'button';
      container.append(actionBtn);
    } else {
      if (actionClickHandler) actionBtn.removeEventListener('click', actionClickHandler);
      if (actionKeyHandler) actionBtn.removeEventListener('keydown', actionKeyHandler);
    }

    const btn = actionBtn;
    const enabled = model.busy !== true && openAction.enabled === true;
    btn.disabled = !enabled;
    if (enabled) btn.removeAttribute('aria-disabled');
    else btn.setAttribute('aria-disabled', 'true');

    actionBindings.clear();
    if (openAction.label !== undefined && openAction.label !== null) {
      actionBindings.bind(btn, 'textContent', openAction.label);
    } else {
      btn.textContent = '';
    }
    if (model.accessible !== undefined && model.accessible !== null) {
      actionBindings.bind(btn, 'aria-label', model.accessible);
    } else if (!labelChanged) {
      btn.removeAttribute('aria-label');
    }

    // 绑定当前代次与按钮实例：过期回调和被替换的旧节点无法再次派发。
    actionClickHandler = () => {
      if (suppressClickOnce) {
        suppressClickOnce = false;
        return;
      }
      fireAction(model, token, btn);
    };
    actionKeyHandler = event => {
      if (event.key !== 'Enter' && event.key !== ' ') return;
      if (event.repeat) {
        event.preventDefault();
        return;
      }
      event.preventDefault();
      suppressClickOnce = true;
      scheduleReset(() => { suppressClickOnce = false; });
      fireAction(model, token, btn);
    };
    btn.addEventListener('click', actionClickHandler);
    btn.addEventListener('keydown', actionKeyHandler);
  }

  function clearInvalid() {
    currentModel = null;
    metaBindings.clear();
    removeActionButton();
    container.setAttribute('data-state', 'unknown');
    container.setAttribute('data-busy', 'false');
    container.hidden = true;
    glyphEl.textContent = STATE_GLYPHS.offline;
    workspaceEl.textContent = '';
    workspaceEl.hidden = true;
    statusEl.textContent = '';
    statusEl.hidden = true;
    srEl.textContent = '';
    srEl.hidden = true;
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
      removeActionButton();
    }

    const known = isKnownState(model.state);
    const state = known ? model.state : 'unknown';
    container.hidden = false;
    container.setAttribute('data-state', state);
    container.setAttribute('data-busy', model.busy === true ? 'true' : 'false');
    glyphEl.textContent = known ? STATE_GLYPHS[state] : '·';

    metaBindings.clear();
    if (model.workspace !== undefined && model.workspace !== null) {
      workspaceEl.hidden = false;
      metaBindings.bind(workspaceEl, 'textContent', model.workspace);
    } else {
      workspaceEl.textContent = '';
      workspaceEl.hidden = true;
    }

    if (model.status !== undefined && model.status !== null) {
      statusEl.hidden = false;
      metaBindings.bind(statusEl, 'textContent', model.status);
    } else {
      statusEl.textContent = '';
      statusEl.hidden = true;
    }

    // 未知状态禁止暴露可执行入口；切语言或同目标更新时复用按钮节点以保住焦点。
    const openAction = known ? findUniqueAction(model.actions, 'open') : null;
    if (openAction) {
      srEl.textContent = '';
      srEl.hidden = true;
      ensureActionButton(model, openAction, token);
    } else {
      removeActionButton();
      if (model.accessible !== undefined && model.accessible !== null) {
        srEl.hidden = false;
        metaBindings.bind(srEl, 'textContent', model.accessible);
      } else {
        srEl.textContent = '';
        srEl.hidden = true;
      }
    }
  }

  function destroy() {
    if (destroyed) return;
    destroyed = true;
    versionToken += 1;
    currentModel = null;
    metaBindings.clear();
    removeActionButton();
    if (container.parentNode) container.parentNode.removeChild(container);
  }

  clearInvalid();
  return { update, destroy };
}
