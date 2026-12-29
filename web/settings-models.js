/* Built-in routes come from the same Host catalog as TUI, never a second model table. */
const SAVED_KEY_MASK = '**********';
const revealedKeys = new WeakMap();
const settingsPresetRows = new Map();
const settingsPresetEntries = new Map([
  ['Qwen Token Plan', { field: 'qwen_entry', values: ['aliyun', 'qianwen'] }],
  ['GLM Coding Plan', { field: 'glm_entry', values: ['bigmodel', 'zai'] }],
  ['MiniMax M Plan', { field: 'minimax_entry', values: ['cn', 'io'] }],
  ['VA Token Plan', { field: 'va_entry', values: ['coding', 'agent'] }],
]);

function renderSettingsPresets(view) {
  const host = modelField('presets');
  if (!host) return;
  const groups = new Map();
  for (const preset of view.presets || []) {
    if (!groups.has(preset.vendor)) groups.set(preset.vendor, []);
    groups.get(preset.vendor).push(preset);
  }
  for (const [vendor, presets] of groups) {
    let row = settingsPresetRows.get(vendor);
    if (!row) { row = settingsPresetRow(vendor); settingsPresetRows.set(vendor, row); host.append(row.element); }
    // 档位可见性（2026-11-28）：Kimi 档位切换后 Host 名单变化，每次
    // 渲染按当前名单重建选项；被隐藏的未保存选择回落活动/默认预设。
    const previous = row.select.value;
    let restored = false;
    while (row.select.firstChild) row.select.removeChild(row.select.firstChild);
    for (const preset of presets) {
      const option = el('option', '', modelCapabilityName(preset.name, preset.image_input));
      option.value = preset.id;
      if (preset.id === previous) restored = true;
      row.select.append(option);
    }
    if (restored) row.select.value = previous; else row.edited = false;
    const active = !view.active_profile && presets.some(preset => preset.id === view.current.preset);
    row.element.classList.toggle('is-current', active);
    row.active.hidden = !active;
    if (!row.edited && active) row.select.value = view.current.preset;
    row.entry?.sync(view);
    row.keys?.sync(view);
    if (row.tier && !row.tierPending) {
      const currentTier = vendor === 'Kimi Coding Plan'
        ? (view.kimi_tier === 'pro' ? 'pro' : 'plus')
        : (view.hy_tier === 'common' ? 'common' : 'hy');
      for (const radio of row.tier.querySelectorAll('input')) radio.checked = radio.value === currentTier;
    }
  }
  for (const [vendor, row] of settingsPresetRows) if (!groups.has(vendor)) { row.element.remove(); settingsPresetRows.delete(vendor); }
}

function settingsPresetEntry(choice, active, key, apply) {
  const group = el('div', 'model-vendor-entry');
  group.setAttribute('role', 'radiogroup');
  CLATI18n.attribute(group, 'aria-label', () => settingsUi(choice.field));
  const radios = choice.values.map(value => {
    const label = el('label'), radio = el('input');
    radio.type = 'radio'; radio.name = choice.field; radio.value = value;
    label.append(radio, el('span', '', () => settingsUi(choice.field + '_' + value)));
    group.append(label);
    return radio;
  });
  let current = choice.values[0], pending = null, notify = () => {};
  const paint = () => { for (const radio of radios) radio.checked = radio.value === (pending ?? current); };
  const disable = disabled => { for (const radio of radios) radio.disabled = disabled; };
  const clear = () => { pending = null; paint(); };
  paint();
  group.addEventListener('change', event => {
    if (!radios.includes(event.target) || event.target.disabled) return;
    const requested = event.target.value;
    pending = requested;
    notify();
    if (active.hidden) return;
    disable(true);
    void modelAction(apply, async () => {
      const submittedKey = presetKeyDraft(key);
      const params = { entry: requested };
      if (submittedKey) params.api_key = submittedKey;
      await rpc('model.preset.entry', params);
      current = requested;
      if (submittedKey && key.value === submittedKey) key.value = '';
    }).finally(() => { clear(); disable(false); });
  });
  return {
    group, disable, clear,
    get pending() { return pending; },
    displayed() { return pending ?? current; },
    onPending(fn) { notify = fn; },
    sync(view) {
      const value = view[choice.field];
      current = choice.values.includes(value) ? value : choice.values[0];
      paint();
    },
  };
}

function settingsPlanTier(vendor, apply) {
  const plan = vendor === 'Kimi Coding Plan'
    ? { field: 'kimi_tier', name: 'kimi-coding-plan-tier', values: ['plus', 'pro'], method: 'model.preset.tier' }
    : vendor === 'Hy Token Plan'
      ? { field: 'hy_tier', name: 'hy-token-plan-tier', values: ['common', 'hy'], method: 'model.preset.hy_tier' }
      : null;
  if (!plan) return null;
  const tier = el('div', 'model-vendor-entry');
  tier.setAttribute('role', 'radiogroup');
  CLATI18n.attribute(tier, 'aria-label', () => settingsUi(plan.field));
  for (const value of plan.values) {
    const label = el('label'), radio = el('input');
    radio.type = 'radio'; radio.name = plan.name; radio.value = value; radio.checked = value === plan.values[0];
    label.append(radio, el('span', '', () => settingsUi(plan.field + '_' + value)));
    tier.append(label);
  }
  let tierPending = null;
  tier.addEventListener('change', event => {
    if (event.target.type !== 'radio' || tierPending) return;
    tierPending = event.target.value;
    for (const radio of tier.querySelectorAll('input')) radio.disabled = true;
    apply.disabled = true;
    void (async () => {
      try {
        await rpc(plan.method, { tier: tierPending });
        await refreshWorkbench();
      } catch (error) {
        CLATI18n.bind(modelField('settings-error'), 'textContent', () => error.message);
      } finally {
        tierPending = null;
        for (const radio of tier.querySelectorAll('input')) radio.disabled = false;
        apply.disabled = false;
        await refreshModelSettings();
      }
    })();
  });
  return { element: tier, get pending() { return tierPending; } };
}

function settingsPresetRow(vendor) {
  const element = el('article', 'settings-card model-vendor'), heading = el('div', 'model-vendor-heading');
  const active = el('small', '', () => settingsUi('active_model'));
  const controls = el('div', 'model-vendor-controls'), select = el('select'), key = el('input');
  const apply = el('button', 'secondary', () => settingsUi('apply_preset')); apply.type = 'button';
  preparePresetKey(key, vendor);
  let row;
  const keys = mountPresetKey(vendor, key, () => row, () => paintPresetApply(apply, key, keys.saved()));
  heading.append(el('strong', '', vendor));
  const entryChoice = settingsPresetEntries.get(vendor);
  const entry = entryChoice ? settingsPresetEntry(entryChoice, active, key, apply) : null;
  const tier = settingsPlanTier(vendor, apply);
  if (entry) { heading.append(entry.group); heading.classList.add('has-entry'); }
  if (tier) { heading.append(tier.element); heading.classList.add('has-entry'); }
  heading.append(active);
  CLATI18n.attribute(select, 'aria-label', () => vendor + ' · ' + CLATI18n.msg('web.model_id'));
  row = {
    element, active, select, entry, keys, edited: false, view: null,
    get tier() { return tier ? tier.element : null; },
    get tierPending() { return tier ? tier.pending : null; },
  };
  entry?.onPending(() => { if (row.view) row.keys.sync(row.view); });
  select.onchange = () => { row.edited = true; };
  apply.onclick = async () => {
    const submittedKey = presetKeyDraft(key);
    if (!submittedKey && !keys.saved()) return;
    const params = { id: select.value };
    if (submittedKey) params.api_key = submittedKey;
    if (entry?.pending) params.entry = entry.pending;
    select.disabled = true;
    entry?.disable(true);
    try {
      await modelAction(apply, async () => {
        await rpc('model.preset.select', params);
        row.edited = false;
        entry?.clear();
        if (key.value === submittedKey) keys.conceal(true);
      });
    } finally {
      select.disabled = false;
      entry?.disable(false);
    }
  };
  controls.append(select, keys.field, apply); element.append(heading, controls);
  return row;
}

function presetKeyDraft(input) {
  const value = input.value.trim();
  const revealed = revealedKeys.get(input) || '';
  if (!value || value === SAVED_KEY_MASK || (revealed && value === revealed)) return '';
  return value;
}

function paintPresetApply(apply, input, saved) {
  const draft = presetKeyDraft(input);
  apply.disabled = !draft && !saved;
  CLATI18n.bind(apply, 'textContent', () => settingsUi(draft ? 'save_key' : 'apply_preset'));
  if (apply.disabled) CLATI18n.bind(apply, 'title', () => settingsUi('key_required'));
  else apply.removeAttribute('title');
}

function preparePresetKey(input, vendor) {
  input.type = 'password'; input.autocomplete = 'new-password'; input.maxLength = 4096;
  CLATI18n.attribute(input, 'aria-label', () => vendor + ' · ' + CLATI18n.msg('web.api_key'));
  CLATI18n.attribute(input, 'placeholder', () => settingsUi('preset_key_hint'));
}

function keyIconButton() {
  const button = el('button', 'icon-button');
  button.type = 'button';
  return button;
}

function paintKeyActions(showButton, copyButton, clearButton, shown) {
  showButton.replaceChildren(svgIcon(shown ? 'eye-off' : 'eye'));
  showButton.setAttribute('aria-pressed', shown ? 'true' : 'false');
  CLATI18n.attribute(showButton, 'aria-label', () => settingsUi(shown ? 'hide_key' : 'show_key'));
  CLATI18n.bind(showButton, 'title', () => settingsUi(shown ? 'hide_key' : 'show_key'));
  copyButton.replaceChildren(svgIcon('copy'));
  CLATI18n.attribute(copyButton, 'aria-label', () => settingsUi('copy_key'));
  CLATI18n.bind(copyButton, 'title', () => settingsUi('copy_key'));
  clearButton.replaceChildren(svgIcon('trash'));
  CLATI18n.attribute(clearButton, 'aria-label', () => settingsUi('clear_key'));
  CLATI18n.bind(clearButton, 'title', () => settingsUi('clear_key'));
}

function runKeyAction(button, action) {
  const target = document.getElementById('model-settings-error');
  if (target) CLATI18n.bind(target, 'textContent', () => '');
  button.disabled = true;
  return Promise.resolve()
    .then(action)
    .catch((error) => { if (target) CLATI18n.bind(target, 'textContent', () => error.message); })
    .finally(() => { button.disabled = false; });
}

function bindKeyReveal(button, input, request, state, paint) {
  button.addEventListener('click', () => runKeyAction(button, async () => {
    if (state.shown) {
      state.shown = false;
      if (input.value === state.revealed) {
        input.type = 'text';
        input.value = SAVED_KEY_MASK;
      } else input.type = 'password';
      revealedKeys.delete(input);
      paint();
      state.onEdit?.();
      return;
    }
    const body = await rpc('model.credential.reveal', request());
    state.revealed = body.api_key || '';
    revealedKeys.set(input, state.revealed);
    input.value = state.revealed;
    input.type = 'text';
    state.shown = true;
    paint();
    state.onEdit?.();
  }));
}

function bindKeyCopy(button, input, request, paint) {
  button.addEventListener('click', () => runKeyAction(button, async () => {
    let text = input.value;
    if (!text || text === SAVED_KEY_MASK) text = (await rpc('model.credential.reveal', request())).api_key || '';
    if (!text || !navigator.clipboard?.writeText) throw CLATI18n.error(CLATI18n.msg('web.copy_failed', {}, 'Copy failed'));
    await navigator.clipboard.writeText(text);
    button.replaceChildren(svgIcon('check'));
    CLATI18n.attribute(button, 'aria-label', () => CLATI18n.msg('web.copied', {}, 'Copied'));
    await new Promise((resolve) => setTimeout(resolve, 900));
    paint();
  }));
}

function bindKeyClear(button, request, label, conceal, host, afterClear) {
  button.addEventListener('click', () => runKeyAction(button, async () => {
    const name = label();
    const message = CLATI18n.msg('settings_ui.clear_key_confirm', { name }, 'Clear the saved API key for {name}? This route returns to not configured.');
    if (!await CLATDialog.confirm(message)) return;
    await rpc('model.credential.clear', request());
    conceal(true);
    host.hidden = true;
    if (afterClear) await afterClear();
  }));
}

function mountKeyActions(input, host, request, label, afterClear, onEdit) {
  const showButton = keyIconButton(), copyButton = keyIconButton(), clearButton = keyIconButton();
  host.append(showButton, copyButton, clearButton);
  const state = { shown: false, revealed: '', onEdit };
  let bound = null;
  const paint = () => paintKeyActions(showButton, copyButton, clearButton, state.shown);
  function conceal(force) {
    const drop = force || input.value === state.revealed;
    state.shown = false;
    input.type = 'password';
    if (drop) input.value = '';
    state.revealed = '';
    paint();
  }
  bindKeyReveal(showButton, input, request, state, paint);
  bindKeyCopy(copyButton, input, request, paint);
  bindKeyClear(clearButton, request, label, conceal, host, afterClear);
  paint();
  return {
    conceal,
    secret() { return state.revealed; },
    ifBlank() {
      if (input.value) return;
      state.shown = false;
      input.type = 'password';
      state.revealed = '';
      paint();
    },
    noteSlot(id) {
      if (bound !== null && bound !== id && input.value && input.value === state.revealed) conceal(true);
      else if (bound !== null && bound !== id && input.value === SAVED_KEY_MASK) input.value = '';
      else if (bound !== null && bound !== id) { state.shown = false; input.type = 'password'; revealedKeys.delete(input); state.revealed = ''; paint(); }
      bound = id;
    },
    syncConfigured(configured) {
      if (!configured) conceal(false);
      host.hidden = !configured;
    },
  };
}

function presetKeySlots(vendor, row) {
  return (row?.view?.preset_keys || []).filter((slot) => slot.vendor === vendor);
}

function mountPresetKey(vendor, input, rowOf, onEdit) {
  const host = el('span', 'model-key-actions');
  host.hidden = true;
  const field = el('div', 'model-key-field');
  field.append(input, host);
  const request = () => {
    const row = rowOf();
    const split = presetKeySlots(vendor, row).some((slot) => slot.entry);
    return split ? { vendor, entry: row?.entry?.displayed() } : { vendor };
  };
  const label = () => {
    const row = rowOf();
    const entry = row?.entry?.displayed();
    const choice = settingsPresetEntries.get(vendor);
    if (!entry || !presetKeySlots(vendor, row).some((slot) => slot.entry) || !choice) return vendor;
    return vendor + ' · ' + settingsUi(choice.field + '_' + entry);
  };
  let saved = false;
  input.addEventListener('input', () => {
    if (presetKeyDraft(input)) input.type = 'password';
    onEdit?.();
  });
  const actions = mountKeyActions(input, host, request, label, async () => {
    await refreshModelSettings();
    await refreshWorkbench();
  }, onEdit);
  return {
    field,
    conceal: actions.conceal,
    saved() { return saved; },
    sync(view) {
      const row = rowOf();
      if (row) row.view = view;
      const slots = (view.preset_keys || []).filter((slot) => slot.vendor === vendor);
      const split = slots.some((slot) => slot.entry);
      const entry = split ? (row?.entry?.displayed() || '') : '';
      actions.noteSlot(vendor + '\n' + entry);
      actions.ifBlank();
      const currentSaved = slots.some((slot) => slot.configured && (!split || slot.entry === entry));
      saved = currentSaved;
      const revealed = revealedKeys.get(input) || '';
      const showingSecret = revealed && input.value === revealed;
      if (!presetKeyDraft(input) && !showingSecret) {
        input.type = currentSaved ? 'text' : 'password';
        input.value = currentSaved ? SAVED_KEY_MASK : '';
      }
      actions.syncConfigured(currentSaved);
      onEdit?.();
      if (!row?.entry) return;
      for (const radio of row.entry.group.querySelectorAll('input')) {
        const keyed = slots.some((slot) => slot.configured && (!slot.entry || slot.entry === radio.value));
        radio.closest('label')?.classList.toggle('has-key', keyed);
      }
    },
  };
}

let profileKeyControls = null;

function installProfileKeyActions() {
  const input = document.getElementById('model-profile-key');
  const host = document.getElementById('model-profile-key-actions');
  if (!input || !host || profileKeyControls) return;
  profileKeyControls = mountKeyActions(input, host, () => ({
    profile: document.getElementById('model-profile-name').value.trim(),
  }), () => document.getElementById('model-profile-name').value.trim() || CLATI18n.msg('web.profile_name', {}, 'Profile'), async () => {
    const name = document.getElementById('model-profile-name').value.trim();
    await refreshModelSettings();
    await refreshWorkbench();
    if (name) await loadModelProfile(name);
  });
  document.getElementById('model-profile-name').addEventListener('input', () => {
    if (input.value && input.value === profileKeyControls.secret()) profileKeyControls.conceal(true);
  });
}

function syncProfileKeyActions(configured) {
  profileKeyControls?.syncConfigured(Boolean(configured));
}

function resetProfileKeyField() {
  profileKeyControls?.conceal(true);
}

function concealModelKeys() {
  profileKeyControls?.conceal(true);
  for (const row of settingsPresetRows.values()) row.keys?.conceal(true);
  for (const row of settingsProfileRows.values()) row.keys?.conceal(true);
}

const settingsProfileRows = new Map();

function renderSettingsProfiles(view) {
  const host = modelField('profiles');
  if (!host) return;
  const cards = view.profile_cards || (view.profiles || []).map((name) => ({ name, model: '', credential_set: false }));
  const seen = new Set();
  for (const card of cards) {
    seen.add(card.name);
    let row = settingsProfileRows.get(card.name);
    if (!row) {
      row = settingsProfileRow(card.name);
      settingsProfileRows.set(card.name, row);
    }
    row.sync(card, view.profile_image_input?.[card.name], card.name === view.active_profile);
    host.append(row.element);
  }
  for (const [name, row] of settingsProfileRows) {
    if (seen.has(name)) continue;
    row.element.remove();
    settingsProfileRows.delete(name);
  }
}

function profileHeadingTool(name, icon, labelKey, fallback) {
  const button = keyIconButton();
  button.replaceChildren(svgIcon(icon));
  const label = () => CLATI18n.msg(labelKey, {}, fallback);
  CLATI18n.attribute(button, 'aria-label', () => CLATI18n.msg('web.line_value_profile_value', { value1: label(), value2: name }, '{value1} profile {value2}'));
  CLATI18n.bind(button, 'title', label);
  return button;
}

const CUSTOM_CONTEXT_STOPS = [
  { value: null, label: null, milestone: false },
  { value: 32_768, label: '32K', milestone: false },
  { value: 65_536, label: '64K', milestone: false },
  { value: 128_000, label: '128K', milestone: true },
  { value: 160_000, label: '160K', milestone: false },
  { value: 200_000, label: '200K', milestone: true },
  { value: 256_000, label: '256K', milestone: false },
  { value: 320_000, label: '320K', milestone: false },
  { value: 400_000, label: '400K', milestone: true },
  { value: 500_000, label: '500K', milestone: false },
  { value: 640_000, label: '640K', milestone: false },
  { value: 800_000, label: '800K', milestone: false },
  { value: 1_000_000, label: '1M', milestone: true },
  { value: 1_250_000, label: '1.25M', milestone: false },
  { value: 1_500_000, label: '1.5M', milestone: false },
  { value: 2_000_000, label: '2M', milestone: true },
];

const CUSTOM_OUTPUT_CHOICES = [null, 4_096, 8_192, 16_384, 32_768, 65_536, 131_072, 262_144, 393_216, 524_288];
const CUSTOM_THINKING_LEVELS = ['low', 'high', 'max'];
const KNOWN_BINARY_TOKEN_LABELS = {
  4096: '4K',
  8192: '8K',
  16384: '16K',
  32768: '32K',
  65536: '64K',
  131072: '128K',
  262144: '256K',
  393216: '384K',
  524288: '512K',
  1048576: '1M',
  2097152: '2M',
};

function formatTokenCount(tokens) {
  if (tokens == null || !Number.isFinite(tokens) || tokens <= 0) return '';
  if (KNOWN_BINARY_TOKEN_LABELS[tokens]) return KNOWN_BINARY_TOKEN_LABELS[tokens];
  if (tokens >= 1_000_000 && tokens % 10_000 === 0) {
    return String(Number((tokens / 1_000_000).toFixed(2))) + 'M';
  }
  if (tokens >= 1_000 && tokens % 1_000 === 0) return String(tokens / 1_000) + 'K';
  return tokens.toLocaleString();
}

function formatContextWindowValue(tokens) {
  return tokens == null
    ? CLATI18n.msg('web.model_context_auto', {}, 'Auto')
    : formatTokenCount(tokens);
}

function contextStopIndex(tokens) {
  if (tokens == null || !Number.isFinite(tokens) || tokens <= 0) return 0;
  let best = 1;
  let bestDiff = Infinity;
  const targetLog = Math.log(tokens);
  for (let i = 1; i < CUSTOM_CONTEXT_STOPS.length; i++) {
    const diff = Math.abs(Math.log(CUSTOM_CONTEXT_STOPS[i].value) - targetLog);
    if (diff < bestDiff) {
      bestDiff = diff;
      best = i;
    }
  }
  return best;
}

function syncOutputLimitSelect(select, tokens, allowCustom) {
  const options = CUSTOM_OUTPUT_CHOICES.map((value) => {
    const option = el('option', '', () => value == null
      ? CLATI18n.msg('web.model_output_default', {}, 'Default')
      : formatTokenCount(value));
    option.value = value == null ? '' : String(value);
    return option;
  });
  const isPreset = tokens == null || CUSTOM_OUTPUT_CHOICES.includes(tokens);
  if (!isPreset && !allowCustom) {
    const extra = el('option', '', () => formatTokenCount(tokens));
    extra.value = String(tokens);
    options.push(extra);
  }
  if (allowCustom) {
    const custom = el('option', '', () => CLATI18n.msg('web.model_output_custom', {}, 'Custom…'));
    custom.value = 'custom';
    options.push(custom);
  }
  select.replaceChildren(...options);
  if (tokens == null) select.value = '';
  else if (isPreset || !allowCustom) select.value = String(tokens);
  else select.value = 'custom';
}

function syncProfileThinkingSelect(select, enabled, levels, activeLevel) {
  const available = Array.isArray(levels) && levels.length ? levels : CUSTOM_THINKING_LEVELS;
  if (!enabled) {
    const off = el('option', '', () => CLATI18n.msg('web.model_thinking_off', {}, 'Off'));
    off.value = '';
    select.replaceChildren(off);
    select.value = '';
    select.disabled = true;
    return;
  }
  select.replaceChildren(...available.map((level) => {
    const option = el('option', '', () => thinkingLevelLabel(level));
    option.value = level;
    return option;
  }));
  const fallback = available[available.length - 1];
  select.value = available.includes(activeLevel) ? activeLevel : fallback;
  select.disabled = false;
}

function buildContextScaleMarks(maxIndex, onSelect) {
  const scale = el('div', 'model-context-scale');
  const marks = CUSTOM_CONTEXT_STOPS.map((stop, index) => {
    const button = el('button', stop.milestone ? 'model-context-milestone' : 'model-context-tick', stop.milestone ? stop.label : '');
    button.type = 'button';
    if (button.style) button.style.left = ((index / maxIndex) * 100) + '%';
    if (index === 0) button.dataset.edge = 'start';
    else if (index === maxIndex) button.dataset.edge = 'end';
    CLATI18n.attribute(button, 'aria-label', () => CLATI18n.msg('web.model_context_window', {}, 'Context window') + ': ' + formatContextWindowValue(stop.value));
    button.addEventListener('click', () => onSelect(stop.value));
    scale.append(button);
    return button;
  });
  return { scale, marks };
}

function createContextWindowControl({ labelPrefix = '', showExactInput = false, onPreview, onCommit } = {}) {
  const maxIndex = CUSTOM_CONTEXT_STOPS.length - 1;
  const element = el('div', 'model-context-control');
  const header = el('div', 'model-context-header');
  const label = el('span', '', () => CLATI18n.msg('web.model_context_window', {}, 'Context window'));
  const meta = el('span', 'model-context-header-meta');
  const output = el('button', 'model-context-value');
  output.type = 'button';
  CLATI18n.attribute(output, 'title', () => CLATI18n.msg('web.model_context_click_to_edit', {}, 'Click to enter exact token count'));
  meta.append(output);
  let exact = null;
  if (showExactInput) {
    exact = el('input', 'model-context-exact');
    exact.type = 'number';
    exact.min = '4096';
    exact.step = '1024';
    exact.inputMode = 'numeric';
    exact.hidden = true;
    CLATI18n.attribute(exact, 'placeholder', () => CLATI18n.msg('web.model_context_auto', {}, 'Auto'));
    CLATI18n.attribute(exact, 'aria-label', () => CLATI18n.msg('web.model_context_window', {}, 'Context window'));
    meta.append(exact);
  }
  header.append(label, meta);

  const sliderWrap = el('div', 'model-context-slider');
  const range = el('input', 'model-context-range');
  range.type = 'range';
  range.min = '0';
  range.max = String(maxIndex);
  range.step = '1';
  range.value = '0';
  CLATI18n.attribute(range, 'aria-label', () => (labelPrefix ? labelPrefix + ' · ' : '') + CLATI18n.msg('web.model_context_window', {}, 'Context window'));
  sliderWrap.append(range);

  let currentValue = null;
  let previewing = false;
  let saving = false;

  const { scale, marks } = buildContextScaleMarks(maxIndex, (tokens) => {
    if (range.disabled || saving) return;
    closeExactInput();
    applyValue(tokens, true);
    onCommit?.(tokens);
  });
  element.append(header, sliderWrap, scale);

  function closeExactInput() {
    if (!exact) return;
    delete exact.dataset.editing;
    exact.hidden = true;
    output.hidden = false;
  }

  function paint(tokens, index) {
    const ratio = index / maxIndex;
    element.dataset.auto = String(tokens == null);
    element.dataset.preview = String(previewing);
    sliderWrap.style?.setProperty?.('--ctx-ratio', String(ratio));
    CLATI18n.bind(output, 'textContent', () => formatContextWindowValue(tokens));
    CLATI18n.attribute(range, 'aria-valuetext', () => formatContextWindowValue(tokens));
    for (const [i, mark] of marks.entries()) {
      mark.dataset.passed = String(tokens != null && i > 0 && i <= index);
      mark.dataset.active = String(i === index);
    }
    if (exact && !exact.dataset.editing) {
      exact.value = tokens == null ? '' : String(tokens);
    }
  }

  function applyValue(tokens, fromUser) {
    currentValue = tokens == null ? null : Number(tokens);
    const index = contextStopIndex(currentValue);
    range.value = String(index);
    paint(currentValue, index);
    if (fromUser) onPreview?.(currentValue);
  }

  range.addEventListener('input', () => {
    previewing = true;
    closeExactInput();
    const stop = CUSTOM_CONTEXT_STOPS[Number(range.value)] || CUSTOM_CONTEXT_STOPS[0];
    applyValue(stop.value, true);
  });
  range.addEventListener('change', () => {
    previewing = false;
    closeExactInput();
    const stop = CUSTOM_CONTEXT_STOPS[Number(range.value)] || CUSTOM_CONTEXT_STOPS[0];
    applyValue(stop.value, true);
    onCommit?.(stop.value);
  });
  if (exact) {
    output.addEventListener('click', () => {
      if (range.disabled || saving) return;
      exact.dataset.editing = 'true';
      exact.value = currentValue == null ? '' : String(currentValue);
      output.hidden = true;
      exact.hidden = false;
      exact.focus?.();
      exact.select?.();
    });
    const commitExact = () => {
      const raw = exact.value.trim();
      if (!raw) {
        closeExactInput();
        applyValue(null, true);
        onCommit?.(null);
        return;
      }
      const parsed = Number(raw);
      if (Number.isInteger(parsed) && parsed >= 4096) {
        closeExactInput();
        applyValue(parsed, true);
        onCommit?.(parsed);
      }
    };
    exact.addEventListener('blur', () => {
      const raw = exact.value.trim();
      if (!raw) {
        commitExact();
        return;
      }
      const parsed = Number(raw);
      if (Number.isInteger(parsed) && parsed >= 4096) {
        commitExact();
      } else {
        closeExactInput();
        paint(currentValue, contextStopIndex(currentValue));
      }
    });
    exact.addEventListener('keydown', (event) => {
      if (event.key === 'Enter') {
        event.preventDefault?.();
        commitExact();
      } else if (event.key === 'Escape') {
        event.stopPropagation?.();
        closeExactInput();
        paint(currentValue, contextStopIndex(currentValue));
      }
    });
    exact.addEventListener('input', () => {
      const raw = exact.value.trim();
      if (!raw) {
        currentValue = null;
        range.value = '0';
        paint(null, 0);
        onPreview?.(null);
        return;
      }
      const parsed = Number(raw);
      if (Number.isInteger(parsed) && parsed >= 4096) {
        currentValue = parsed;
        const index = contextStopIndex(parsed);
        range.value = String(index);
        paint(parsed, index);
        onPreview?.(parsed);
      }
    });
  }

  paint(null, 0);
  return {
    element, range, output, exact, marks,
    getValue: () => currentValue,
    readValidated() {
      if (exact && !exact.hidden) {
        const raw = exact.value.trim();
        if (!raw) return null;
        const parsed = Number(raw);
        if (!Number.isInteger(parsed) || parsed < 4096) {
          throw CLATI18n.error(CLATI18n.msg('web.model_context_invalid', {}, 'Context window must be at least 4,096 tokens.'));
        }
        return parsed;
      }
      if (currentValue != null && (!Number.isInteger(currentValue) || currentValue < 4096)) {
        throw CLATI18n.error(CLATI18n.msg('web.model_context_invalid', {}, 'Context window must be at least 4,096 tokens.'));
      }
      return currentValue;
    },
    sync(tokens) {
      if (previewing || saving) return;
      closeExactInput();
      applyValue(tokens ?? null, false);
    },
    setDisabled(disabled) {
      range.disabled = Boolean(disabled);
      output.disabled = Boolean(disabled);
      if (exact) exact.disabled = Boolean(disabled);
      for (const mark of marks) mark.disabled = Boolean(disabled);
    },
    setSaving(next) {
      saving = Boolean(next);
      element.dataset.saving = String(saving);
    },
  };
}

function createProfileModelRow(initial, { onChange, onRemove } = {}) {
  const item = el('article', 'model-profile-model-item');
  const top = el('div', 'model-profile-model-top');
  const iconWrap = el('span', 'model-profile-model-icon');
  iconWrap.setAttribute('aria-hidden', 'true');

  const idInput = el('input');
  idInput.type = 'text';
  idInput.maxLength = 256;
  idInput.autocomplete = 'off';
  idInput.value = initial.id || '';
  CLATI18n.attribute(idInput, 'placeholder', () => CLATI18n.msg('web.model_id_placeholder', {}, 'Model ID (e.g. deepseek-v4, glm-5.3, qwen3.8-max)'));
  CLATI18n.attribute(idInput, 'aria-label', () => CLATI18n.msg('web.model_id', {}, 'Model ID'));

  const familySelect = el('select', 'model-profile-model-family');
  CLATI18n.attribute(familySelect, 'aria-label', () => CLATI18n.msg('web.model_family', {}, 'Model family'));
  const optGeneric = el('option', '', () => CLATI18n.msg('web.model_family_generic_option', {}, 'Generic (GLM / Qwen / Kimi / MiniMax / Open-source)'));
  optGeneric.value = '';
  const optDeepSeek = el('option', '', () => CLATI18n.msg('web.model_family_deepseek_option', {}, 'DeepSeek (optimized)'));
  optDeepSeek.value = 'deepseek';
  familySelect.append(optGeneric, optDeepSeek);
  familySelect.value = initial.model_family || '';

  const removeBtn = el('button', 'icon-button model-profile-model-remove');
  removeBtn.type = 'button';
  removeBtn.append(svgIcon('trash'));
  CLATI18n.attribute(removeBtn, 'aria-label', () => CLATI18n.msg('web.remove_model', {}, 'Remove model'));
  CLATI18n.bind(removeBtn, 'title', () => CLATI18n.msg('web.remove_model', {}, 'Remove model'));

  const paintIcon = () => {
    const iconName = typeof modelFamilyIcon === 'function' ? modelFamilyIcon(idInput.value.trim()) : 'model-default';
    iconWrap.replaceChildren(svgIcon(iconName));
  };
  paintIcon();
  idInput.addEventListener('input', () => { paintIcon(); onChange?.(); });
  familySelect.addEventListener('change', () => onChange?.());
  removeBtn.addEventListener('click', () => onRemove?.());
  top.append(iconWrap, idInput, familySelect, removeBtn);

  const bottom = el('div', 'model-profile-model-bottom');
  const tuning = el('div', 'model-profile-model-tuning');

  const switchField = el('label', 'model-profile-switch-field');
  const switchLabel = el('span', '', () => CLATI18n.msg('web.model_thinking', {}, 'Thinking'));
  const thinkingSwitch = el('input', 'settings-switch');
  thinkingSwitch.type = 'checkbox';
  thinkingSwitch.setAttribute('role', 'switch');
  thinkingSwitch.checked = Boolean(initial.thinking_enabled);
  switchField.append(switchLabel, thinkingSwitch);

  const levels = Array.isArray(initial.thinking_levels) && initial.thinking_levels.length
    ? initial.thinking_levels : CUSTOM_THINKING_LEVELS;
  let lastLevel = initial.thinking_level && levels.includes(initial.thinking_level)
    ? initial.thinking_level : levels[levels.length - 1];

  const intensityField = el('label', 'model-profile-inline-field');
  const intensityLabel = el('span', '', () => CLATI18n.msg('web.model_thinking_intensity', {}, 'Thinking intensity'));
  const intensitySelect = el('select', 'model-profile-thinking-select');
  syncProfileThinkingSelect(intensitySelect, thinkingSwitch.checked, levels, lastLevel);
  intensityField.append(intensityLabel, intensitySelect);

  const outputField = el('label', 'model-profile-inline-field');
  const outputLabel = el('span', '', () => CLATI18n.msg('web.model_output_limit', {}, 'Max output'));
  const outputWrap = el('span', 'model-output-field');
  const outputSelect = el('select', 'model-profile-output-select');
  const outputCustom = el('input', 'model-profile-output-custom');
  outputCustom.type = 'number';
  outputCustom.min = '1';
  outputCustom.step = '1024';
  outputCustom.inputMode = 'numeric';
  CLATI18n.attribute(outputCustom, 'aria-label', () => CLATI18n.msg('web.model_output_limit', {}, 'Max output'));
  syncOutputLimitSelect(outputSelect, initial.output_limit ?? null, true);
  outputCustom.hidden = outputSelect.value !== 'custom';
  outputCustom.value = initial.output_limit != null && outputSelect.value === 'custom' ? String(initial.output_limit) : '';
  outputWrap.append(outputSelect, outputCustom);
  outputField.append(outputLabel, outputWrap);

  thinkingSwitch.addEventListener('change', () => {
    syncProfileThinkingSelect(intensitySelect, Boolean(thinkingSwitch.checked), levels, lastLevel);
    onChange?.();
  });
  intensitySelect.addEventListener('change', () => {
    if (intensitySelect.value) lastLevel = intensitySelect.value;
    onChange?.();
  });
  outputSelect.addEventListener('change', () => {
    outputCustom.hidden = outputSelect.value !== 'custom';
    if (!outputCustom.hidden && !outputCustom.value) outputCustom.focus?.();
    onChange?.();
  });
  outputCustom.addEventListener('input', () => onChange?.());
  tuning.append(switchField, intensityField, outputField);

  const contextControl = createContextWindowControl({
    showExactInput: true,
    onPreview: () => onChange?.(),
    onCommit: () => onChange?.(),
  });
  contextControl.sync(initial.max_context_tokens ?? null);
  bottom.append(tuning, contextControl.element);
  item.append(top, bottom);

  return {
    element: item,
    idInput,
    familySelect,
    thinkingSwitch,
    intensitySelect,
    outputSelect,
    outputCustom,
    removeBtn,
    contextControl,
    read() {
      const id = idInput.value.trim();
      if (!id) {
        idInput.focus?.();
        throw CLATI18n.error(CLATI18n.msg('web.model_profile_models_required', {}, 'Add at least one model and fill in every model ID.'));
      }
      const maxContext = contextControl.readValidated();
      let outputLimit = null;
      if (outputSelect.value === 'custom') {
        const raw = outputCustom.value.trim();
        const parsed = Number(raw);
        if (!raw || !Number.isInteger(parsed) || parsed < 1) {
          outputCustom.focus?.();
          throw CLATI18n.error(CLATI18n.msg('web.model_output_invalid', {}, 'Max output must be a positive integer.'));
        }
        outputLimit = parsed;
      } else if (outputSelect.value) {
        outputLimit = Number(outputSelect.value);
      }
      const customThinking = Boolean(thinkingSwitch.checked);
      return {
        id,
        model_family: familySelect.value || null,
        max_context_tokens: maxContext,
        output_limit: outputLimit,
        custom_thinking: customThinking,
        thinking_level: customThinking ? (intensitySelect.value || lastLevel || 'max') : null,
      };
    },
  };
}

function createProfileModelListEditor(host, countBadge, { onChange } = {}) {
  let rows = [];

  function syncMeta() {
    if (countBadge) countBadge.textContent = String(rows.length);
    for (const [index, row] of rows.entries()) {
      row.removeBtn.disabled = rows.length <= 1;
      if (index === 0) row.idInput.id = 'model-profile-model';
      else if (row.idInput.id === 'model-profile-model') row.idInput.removeAttribute?.('id');
    }
  }

  function addModel(initial = {}, focus = false) {
    if (rows.length >= 32) return null;
    const defaults = {
      id: '',
      model_family: null,
      max_context_tokens: 128_000,
      output_limit: 32_768,
      thinking_enabled: false,
      thinking_levels: CUSTOM_THINKING_LEVELS,
      thinking_level: 'max',
      ...initial,
    };
    const row = createProfileModelRow(defaults, {
      onChange,
      onRemove: () => {
        if (rows.length <= 1) return;
        rows = rows.filter((entry) => entry !== row);
        row.element.remove();
        syncMeta();
        onChange?.();
      },
    });
    rows.push(row);
    host.append(row.element);
    syncMeta();
    if (focus) row.idInput.focus?.();
    return row;
  }

  function reset(entries) {
    rows = [];
    host.replaceChildren();
    const list = Array.isArray(entries) && entries.length ? entries : [{}];
    for (const entry of list) addModel(entry, false);
    syncMeta();
  }

  function read() {
    if (!rows.length) {
      throw CLATI18n.error(CLATI18n.msg('web.model_profile_models_required', {}, 'Add at least one model and fill in every model ID.'));
    }
    const result = [];
    const seen = new Set();
    for (const row of rows) {
      const parsed = row.read();
      if (seen.has(parsed.id)) {
        row.idInput.focus?.();
        throw CLATI18n.error(CLATI18n.msg('web.model_profile_duplicate_model', { value1: parsed.id }, 'Duplicate model ID: {value1}'));
      }
      seen.add(parsed.id);
      result.push(parsed);
    }
    return result;
  }

  return {
    addModel,
    reset,
    read,
    getRows: () => rows,
  };
}

function settingsProfileRow(name) {
  const element = el('article', 'settings-card model-profile');
  const heading = el('div', 'model-vendor-heading');
  const title = el('strong', '', name);
  const tools = el('span', 'model-profile-tools');
  const edit = profileHeadingTool(name, 'edit', 'web.edit_short', 'Edit');
  const remove = profileHeadingTool(name, 'trash', 'web.delete_short', 'Delete');
  const active = el('small', '', () => settingsUi('active_model'));
  tools.append(edit, remove);
  heading.append(title, tools, active);
  const controls = el('div', 'model-vendor-controls');
  const select = el('select');
  const key = el('input');
  const apply = el('button', 'secondary', () => settingsUi('apply_preset'));
  apply.type = 'button';
  preparePresetKey(key, name);
  CLATI18n.attribute(select, 'aria-label', () => name + ' · ' + CLATI18n.msg('web.model_id'));
  const keys = mountProfileKey(name, key, () => paintProfileApply(apply, key));
  select.addEventListener('change', () => { select.dataset.chosen = select.value; });
  edit.addEventListener('click', () => modelAction(edit, () => loadModelProfile(name)));
  remove.addEventListener('click', () => modelAction(remove, async () => {
    const message = CLATI18n.msg('web.line_delete_profile_value_an_active_profile_falls_back_to_the_next_saved_profile_or_an_unconfigured_model', { value1: name }, 'Delete profile “{value1}”? An active profile falls back to the next saved profile, or an unconfigured model.');
    if (!await CLATDialog.confirm(message)) return;
    await rpc('model.profile.delete', { name });
  }));
  apply.addEventListener('click', () => {
    const model = select.value;
    delete select.dataset.chosen;
    return activateSavedProfile(name, key, keys, apply, model);
  });
  controls.append(select, keys.field, apply);
  element.append(heading, controls);
  return {
    element, keys, active,
    sync(card, image, isCurrent) {
      element.classList.toggle('is-current', isCurrent);
      active.hidden = !isCurrent;
      CLATI18n.bind(title, 'textContent', () => modelCapabilityName(name, image));
      const models = card.models?.length ? card.models : [card.model || name];
      const chosen = select.dataset.chosen;
      select.replaceChildren(...models.map((model) => {
        const option = el('option', '', () => modelCapabilityName(model, image));
        option.value = model;
        return option;
      }));
      select.value = chosen && models.includes(chosen) ? chosen : (models.includes(card.model) ? card.model : models[0]);
      keys.sync(Boolean(card.credential_set));
    },
  };
}

function mountProfileKey(name, input, onEdit) {
  const host = el('span', 'model-key-actions');
  host.hidden = true;
  const field = el('div', 'model-key-field');
  field.append(input, host);
  let saved = false;
  input.addEventListener('input', () => {
    if (presetKeyDraft(input)) input.type = 'password';
    onEdit?.();
  });
  const actions = mountKeyActions(input, host, () => ({ profile: name }), () => name, async () => {
    await refreshModelSettings();
    await refreshWorkbench();
  }, onEdit);
  return {
    field,
    conceal: actions.conceal,
    saved: () => saved,
    sync(configured) {
      actions.noteSlot(name);
      actions.ifBlank();
      saved = Boolean(configured);
      const revealed = revealedKeys.get(input) || '';
      if (!presetKeyDraft(input) && !(revealed && input.value === revealed)) {
        input.type = saved ? 'text' : 'password';
        input.value = saved ? SAVED_KEY_MASK : '';
      }
      actions.syncConfigured(saved);
      onEdit?.();
    },
  };
}

function paintProfileApply(apply, input) {
  const draft = presetKeyDraft(input);
  apply.disabled = false;
  CLATI18n.bind(apply, 'textContent', () => settingsUi(draft ? 'save_key' : 'apply_preset'));
  apply.removeAttribute('title');
}

async function activateSavedProfile(name, key, keys, apply, model) {
  const submitted = presetKeyDraft(key);
  await modelAction(apply, async () => {
    if (submitted) {
      const route = await rpc('model.profile.get', { name });
      if (!route) throw CLATI18n.error(CLATI18n.msg('web.profile_no_longer_exists', {}, 'Profile no longer exists'));
      await rpc('model.profile.save', {
        name,
        protocol: route.protocol,
        model: route.model,
        endpoint: route.endpoint,
        request_path: route.request_path,
        api_key: submitted,
      });
      if (key.value === submitted) keys.conceal(true);
    }
    await rpc('model.profile.activate', { name, model });
  });
}

function thinkingLevelLabel(level) {
  return ['minimal','low','medium','high','xhigh','max'].includes(level)
    ? CLATI18n.msg('thinking_level.'+level) : level;
}

function bindThinkingTickHover(slider, ticks) {
  const control = slider.parentElement;
  function hover(tick) {
    const previous = ticks.querySelector('[data-hovered]');
    if (previous === tick) return;
    previous?.removeAttribute('data-hovered');
    if (tick) tick.dataset.hovered = '';
  }
  control.onpointermove = (event) => {
    if (event.pointerType === 'touch' || slider.disabled && !('saving' in slider.dataset)) return hover(null);
    const { left, top, width, height } = ticks.getBoundingClientRect();
    const intervals = ticks.childElementCount - 1;
    if (intervals < 1 || width <= 0) return hover(null);
    const offset = event.clientX - left;
    const step = width / intervals;
    const index = Math.round(offset / step);
    const distance = Math.hypot(offset - index * step, event.clientY - (top + height / 2));
    hover(distance <= 9 ? ticks.children[index] : null);
  };
  control.onpointerleave = control.onpointercancel = () => hover(null);
}

function renderThinkingSlider(current) {
  const slider=document.getElementById('model-thinking'),output=document.getElementById('model-thinking-value');
  const ticks=document.getElementById('model-thinking-ticks'),levels=current.thinking_levels||[];
  const serialized = JSON.stringify(levels);
  if (slider.dataset.levels !== serialized) {
    ticks.replaceChildren(...levels.map((level,index)=>{
      const tick=el('span');
      tick.style.left=((index/(levels.length-1)||0)*100)+'%';return tick;
    }));
    slider.dataset.levels = serialized;
    bindThinkingTickHover(slider, ticks);
  }
  slider.dataset.adjustable=String(levels.length>1);
  slider.max=String(Math.max(0,levels.length-1));
  slider.value=String(levels.indexOf(current.thinking_level)>=0?levels.indexOf(current.thinking_level):Math.max(0,levels.length-1));
  slider.disabled=levels.length<2||state.modelSelectionPending||state.switching||state.compactionActive;
  function paint(preview) {
    const level=levels[Number(slider.value)];
    CLATI18n.bind(output,'textContent',()=>!levels.length?CLATI18n.msg('web.not_adjustable')
      :!preview&&!current.thinking_level?CLATI18n.msg('web.choose_intensity'):thinkingLevelLabel(level));
    CLATI18n.attribute(slider,'aria-valuetext',()=>!levels.length?CLATI18n.msg('web.not_adjustable'):thinkingLevelLabel(level));
    slider.parentElement.style.setProperty('--thinking-ratio',String(Number(slider.value)/(levels.length-1)||0));
    for(const [index,tick] of [...ticks.children].entries())tick.dataset.filled=String(index<=Number(slider.value));
  }
  slider.oninput=()=>paint(true);paint(false);
}
