/* B2 · 工作环境选择器（UI-1）：触发器 + 原生按钮列表弹层，仅发出选择意图。 */
function createMcWorkspacePicker(root, options) {
  const bind = options && typeof options.bind === 'function' ? options.bind : () => () => {};
  const emit = options && typeof options.emit === 'function' ? options.emit : () => {};
  const doc = root && root.ownerDocument;
  if (!doc) {
    return { update() {}, destroy() {} };
  }

  const VALID_TYPES = new Set(['local', 'new', 'existing']);
  const instanceId = 'mc-wp-' + Math.random().toString(36).slice(2, 10);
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

  function analyzeOptions(rawOptions) {
    if (!Array.isArray(rawOptions)) return { items: [], counts: new Map() };
    const counts = new Map();
    const items = [];
    for (const item of rawOptions) {
      if (!item || typeof item !== 'object' || !nonEmptyString(item.id)) continue;
      counts.set(item.id, (counts.get(item.id) || 0) + 1);
      if (!VALID_TYPES.has(item.type)) continue;
      items.push(item);
    }
    return { items, counts };
  }

  const container = makeEl('div', 'mc-workspace-picker');
  const labelEl = makeEl('span', 'mc-workspace-picker__label');
  labelEl.id = instanceId + '-label';

  const staticEl = makeEl('div', 'mc-workspace-picker__static');
  const staticValueEl = makeEl('span', 'mc-workspace-picker__value');
  const staticDetailEl = makeEl('span', 'mc-workspace-picker__detail');
  staticEl.append(staticValueEl, staticDetailEl);

  const triggerBtn = makeEl('button', 'mc-workspace-picker__trigger');
  triggerBtn.type = 'button';
  triggerBtn.setAttribute('aria-expanded', 'false');
  const panelEl = makeEl('div', 'mc-workspace-picker__panel');
  panelEl.id = instanceId + '-panel';
  panelEl.hidden = true;
  triggerBtn.setAttribute('aria-controls', panelEl.id);

  const triggerValueEl = makeEl('span', 'mc-workspace-picker__value');
  triggerValueEl.id = instanceId + '-value';
  const triggerDetailEl = makeEl('span', 'mc-workspace-picker__detail');
  const chevronEl = makeEl('span', 'mc-workspace-picker__chevron');
  chevronEl.setAttribute('aria-hidden', 'true');
  chevronEl.textContent = '▾';
  triggerBtn.append(triggerValueEl, triggerDetailEl, chevronEl);

  const noticeEl = makeEl('p', 'mc-workspace-picker__notice');
  noticeEl.id = instanceId + '-notice';
  noticeEl.hidden = true;

  container.append(labelEl, staticEl, triggerBtn, panelEl, noticeEl);
  root.append(container);

  const chromeBindings = createDisposerGroup();
  const optionRecords = new Map(); // id -> { row, button, mark, text, detail, hint, bindings, clickHandler, keyHandler, suppressClick }

  let destroyed = false;
  let versionToken = 0;
  let currentModel = null;
  let currentItems = [];
  let currentCounts = new Map();
  let isOpen = false;
  let staticMode = true;
  let triggerSuppressClick = false;

  function focusSafely(node) {
    if (!node || typeof node.focus !== 'function') return;
    try { node.focus({ preventScroll: true }); } catch { node.focus(); }
  }

  function setOpen(open, restoreFocus) {
    const next = Boolean(open) && !staticMode && !destroyed && Boolean(currentModel) && currentModel.busy !== true;
    isOpen = next;
    panelEl.hidden = !next;
    triggerBtn.setAttribute('aria-expanded', next ? 'true' : 'false');
    container.setAttribute('data-open', next ? 'true' : 'false');
    if (!next && restoreFocus) {
      focusSafely(triggerBtn);
    }
  }

  function getEnabledOptionButtons() {
    const buttons = [];
    for (const item of currentItems) {
      const rec = optionRecords.get(item.id);
      if (rec && !rec.button.disabled) buttons.push(rec.button);
    }
    return buttons;
  }

  function disposeOptionRecord(rec) {
    rec.bindings.clear();
    if (rec.clickHandler) rec.button.removeEventListener('click', rec.clickHandler);
    if (rec.keyHandler) rec.button.removeEventListener('keydown', rec.keyHandler);
    if (rec.row.parentNode) rec.row.parentNode.removeChild(rec.row);
  }

  function clearAllOptions() {
    for (const rec of optionRecords.values()) disposeOptionRecord(rec);
    optionRecords.clear();
  }

  function isOptionActivatable(model, expectedToken, id, expectedBtn) {
    if (destroyed || !currentModel || expectedToken !== versionToken) return false;
    if (currentModel !== model) return false;
    if (currentModel.version !== 1 || currentModel.busy === true) return false;
    if (!nonEmptyString(currentModel.subject) || !nonEmptyString(currentModel.revision)) return false;
    if (currentCounts.get(id) !== 1) return false;
    const rec = optionRecords.get(id);
    if (!rec || (expectedBtn && rec.button !== expectedBtn)) return false;
    const item = currentItems.find(entry => entry.id === id);
    return Boolean(item && item.enabled === true && VALID_TYPES.has(item.type));
  }

  function chooseOption(model, expectedToken, id, expectedBtn) {
    if (!isOptionActivatable(model, expectedToken, id, expectedBtn)) return;
    setOpen(false, true);
    emit({
      kind: 'choose',
      subject: model.subject,
      revision: model.revision,
      id,
    });
  }

  function onTriggerActivate(openAndEnter) {
    if (destroyed || staticMode || !currentModel || currentModel.busy === true) return;
    const next = openAndEnter ? true : !isOpen;
    setOpen(next, false);
    if (next && openAndEnter) {
      const enabled = getEnabledOptionButtons();
      if (enabled.length > 0) focusSafely(enabled[0]);
    }
  }

  const onTriggerClick = () => {
    if (triggerSuppressClick) {
      triggerSuppressClick = false;
      return;
    }
    onTriggerActivate(false);
  };

  const scheduleReset = fn => Promise.resolve().then(fn);
  const onTriggerKeydown = event => {
    if (event.key === 'Escape' && isOpen) {
      event.preventDefault();
      setOpen(false, true);
      return;
    }
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      if (typeof event.stopPropagation === 'function') event.stopPropagation();
      onTriggerActivate(true);
      return;
    }
    if (event.key === 'Enter' || event.key === ' ') {
      if (event.repeat) {
        event.preventDefault();
        return;
      }
      event.preventDefault();
      triggerSuppressClick = true;
      scheduleReset(() => { triggerSuppressClick = false; });
      onTriggerActivate(false);
    }
  };

  const onContainerKeydown = event => {
    if (!isOpen) return;
    if (event.key === 'Escape') {
      event.preventDefault();
      setOpen(false, true);
      return;
    }
    if (event.target === triggerBtn) return;
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
    const buttons = getEnabledOptionButtons();
    if (buttons.length === 0) return;
    const active = doc.activeElement;
    const index = buttons.indexOf(active);
    if (index < 0) return;
    event.preventDefault();
    const nextIndex = event.key === 'Home'
      ? 0
      : event.key === 'End'
        ? buttons.length - 1
        : (index + (event.key === 'ArrowUp' ? -1 : 1) + buttons.length) % buttons.length;
    focusSafely(buttons[nextIndex]);
  };

  const onContainerFocusout = event => {
    if (!isOpen) return;
    const next = event && event.relatedTarget;
    if (next && typeof container.contains === 'function' && !container.contains(next)) {
      setOpen(false, false);
    }
  };

  triggerBtn.addEventListener('click', onTriggerClick);
  triggerBtn.addEventListener('keydown', onTriggerKeydown);
  container.addEventListener('keydown', onContainerKeydown);
  container.addEventListener('focusout', onContainerFocusout);

  function renderSelectedSummary(targetVal, targetDetail, selectedItem) {
    targetVal.textContent = '';
    if (selectedItem && selectedItem.label !== undefined && selectedItem.label !== null) {
      chromeBindings.bind(targetVal, 'textContent', selectedItem.label);
    }
    if (selectedItem && nonEmptyString(selectedItem.detail)) {
      targetDetail.textContent = selectedItem.detail;
      targetDetail.hidden = false;
    } else {
      targetDetail.textContent = '';
      targetDetail.hidden = true;
    }
  }

  function clearInvalid() {
    currentModel = null;
    currentItems = [];
    currentCounts = new Map();
    staticMode = true;
    setOpen(false, false);
    chromeBindings.clear();
    clearAllOptions();
    container.hidden = true;
    container.setAttribute('data-busy', 'false');
    labelEl.textContent = '';
    labelEl.hidden = true;
    staticEl.hidden = true;
    triggerBtn.hidden = true;
    triggerBtn.disabled = true;
    triggerBtn.setAttribute('aria-disabled', 'true');
    noticeEl.textContent = '';
    noticeEl.hidden = true;
    staticValueEl.textContent = '';
    staticDetailEl.textContent = '';
    triggerValueEl.textContent = '';
    triggerDetailEl.textContent = '';
  }

  function syncOptions(model, items, counts, token) {
    const keptIds = new Set();
    for (const item of items) {
      if (counts.get(item.id) !== 1) {
        // 重复 ID 不可作为唯一选项身份，避免误派发。
        continue;
      }
      keptIds.add(item.id);
      let rec = optionRecords.get(item.id);
      if (!rec) {
        const row = makeEl('div', 'mc-workspace-picker__item');
        const button = makeEl('button', 'mc-workspace-picker__option');
        button.type = 'button';
        const mark = makeEl('span', 'mc-workspace-picker__mark');
        mark.setAttribute('aria-hidden', 'true');
        const text = makeEl('span', 'mc-workspace-picker__option-label');
        const detail = makeEl('span', 'mc-workspace-picker__option-detail');
        const hint = makeEl('span', 'mc-workspace-picker__hint');
        hint.id = instanceId + '-hint-' + Math.random().toString(36).slice(2, 8);
        button.append(mark, text, detail);
        row.append(button, hint);
        rec = {
          row, button, mark, text, detail, hint,
          bindings: createDisposerGroup(),
          clickHandler: null,
          keyHandler: null,
          suppressClick: false,
        };
        optionRecords.set(item.id, rec);
      } else {
        if (rec.clickHandler) rec.button.removeEventListener('click', rec.clickHandler);
        if (rec.keyHandler) rec.button.removeEventListener('keydown', rec.keyHandler);
      }

      const selected = model.selected === item.id;
      const enabled = model.busy !== true && item.enabled === true;
      rec.row.setAttribute('data-type', item.type);
      rec.button.setAttribute('aria-pressed', selected ? 'true' : 'false');
      rec.mark.textContent = selected ? '✓' : '';
      rec.button.disabled = !enabled;
      if (enabled) rec.button.removeAttribute('aria-disabled');
      else rec.button.setAttribute('aria-disabled', 'true');

      rec.bindings.clear();
      if (item.label !== undefined && item.label !== null) {
        rec.bindings.bind(rec.text, 'textContent', item.label);
      } else {
        rec.text.textContent = '';
      }
      if (nonEmptyString(item.detail)) {
        rec.detail.textContent = item.detail;
        rec.detail.hidden = false;
      } else {
        rec.detail.textContent = '';
        rec.detail.hidden = true;
      }
      if (item.hint !== undefined && item.hint !== null) {
        rec.hint.hidden = false;
        rec.bindings.bind(rec.hint, 'textContent', item.hint);
        rec.button.setAttribute('aria-describedby', rec.hint.id);
      } else {
        rec.hint.textContent = '';
        rec.hint.hidden = true;
        rec.button.removeAttribute('aria-describedby');
      }

      const optionId = item.id;
      const btn = rec.button;
      rec.clickHandler = () => {
        if (rec.suppressClick) {
          rec.suppressClick = false;
          return;
        }
        chooseOption(model, token, optionId, btn);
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
        chooseOption(model, token, optionId, btn);
      };
      btn.addEventListener('click', rec.clickHandler);
      btn.addEventListener('keydown', rec.keyHandler);
      // 保持与传入数组完全一致的顺序；已有节点 move/append 不会重建按钮自身。
      if (rec.row.parentNode !== panelEl) {
        panelEl.append(rec.row);
      }
    }

    // 先移除失效节点，再按传入顺序原地对齐，避免错位重排并保住已有节点焦点。
    for (const [id, rec] of [...optionRecords.entries()]) {
      if (!keptIds.has(id)) {
        disposeOptionRecord(rec);
        optionRecords.delete(id);
      }
    }

    const orderedRows = items.filter(item => keptIds.has(item.id)).map(item => optionRecords.get(item.id).row);
    for (let i = 0; i < orderedRows.length; i += 1) {
      if (panelEl.children[i] !== orderedRows[i]) {
        if (typeof panelEl.insertBefore === 'function') {
          panelEl.insertBefore(orderedRows[i], panelEl.children[i] || null);
        } else {
          for (let j = i; j < orderedRows.length; j += 1) panelEl.append(orderedRows[j]);
          break;
        }
      }
    }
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
    const subjectChanged = previousSubject !== model.subject;
    currentModel = model;
    if (subjectChanged) {
      isOpen = false;
      clearAllOptions();
    }

    const { items, counts } = analyzeOptions(model.options);
    const uniqueItems = items.filter(item => counts.get(item.id) === 1);
    currentItems = uniqueItems;
    currentCounts = counts;

    const selectedItem = nonEmptyString(model.selected) && counts.get(model.selected) === 1
      ? uniqueItems.find(item => item.id === model.selected) || null
      : null;

    // 非 Git 等仅含单个当前环境（或空列表）时呈静态展示，不出现虚构按钮。
    const hasAlternative = uniqueItems.length > 1 || (uniqueItems.length === 1 && !selectedItem && uniqueItems[0].enabled === true);
    staticMode = !hasAlternative;
    const busy = model.busy === true;

    container.hidden = false;
    container.setAttribute('data-busy', busy ? 'true' : 'false');
    chromeBindings.clear();

    if (model.label !== undefined && model.label !== null) {
      labelEl.hidden = false;
      chromeBindings.bind(labelEl, 'textContent', model.label);
      triggerBtn.setAttribute('aria-labelledby', labelEl.id + ' ' + triggerValueEl.id);
    } else {
      labelEl.textContent = '';
      labelEl.hidden = true;
      triggerBtn.removeAttribute('aria-labelledby');
    }

    if (!triggerValueEl.id) triggerValueEl.id = instanceId + '-value';

    if (staticMode) {
      clearAllOptions();
      staticEl.hidden = false;
      triggerBtn.hidden = true;
      triggerBtn.disabled = true;
      triggerBtn.setAttribute('aria-disabled', 'true');
      renderSelectedSummary(staticValueEl, staticDetailEl, selectedItem);
      setOpen(false, false);
    } else {
      staticEl.hidden = true;
      triggerBtn.hidden = false;
      triggerBtn.disabled = busy;
      if (busy) triggerBtn.setAttribute('aria-disabled', 'true');
      else triggerBtn.removeAttribute('aria-disabled');
      renderSelectedSummary(triggerValueEl, triggerDetailEl, selectedItem);
      syncOptions(model, uniqueItems, counts, token);
      if (busy || subjectChanged) setOpen(false, false);
      else setOpen(isOpen, false);
    }

    if (model.notice !== undefined && model.notice !== null) {
      noticeEl.hidden = false;
      chromeBindings.bind(noticeEl, 'textContent', model.notice);
      if (!staticMode) triggerBtn.setAttribute('aria-describedby', noticeEl.id);
    } else {
      noticeEl.textContent = '';
      noticeEl.hidden = true;
      triggerBtn.removeAttribute('aria-describedby');
    }
  }

  function destroy() {
    if (destroyed) return;
    destroyed = true;
    versionToken += 1;
    currentModel = null;
    currentItems = [];
    currentCounts = new Map();
    isOpen = false;
    chromeBindings.clear();
    clearAllOptions();
    triggerBtn.removeEventListener('click', onTriggerClick);
    triggerBtn.removeEventListener('keydown', onTriggerKeydown);
    container.removeEventListener('keydown', onContainerKeydown);
    container.removeEventListener('focusout', onContainerFocusout);
    if (container.parentNode) container.parentNode.removeChild(container);
  }

  clearInvalid();
  return { update, destroy };
}
