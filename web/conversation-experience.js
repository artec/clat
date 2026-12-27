let liveMessageBase=Infinity, liveMessageNodes=[];
let composerBeam=null, outputSpeed=null;
/* Conversation-only presentation. Core owns timestamps, usage and followup admission. */
function experienceText(key, params = {}) { return CLATI18n.msg(`experience.${key}`, params); }
function formatMessageTime(time, now = Date.now()) {
  const date = new Date(time), today = new Date(now);
  if (!Number.isFinite(time) || time <= 0 || Number.isNaN(date.getTime())) return experienceText('time_unknown');
  return date.toDateString() === today.toDateString()
    ? date.toLocaleTimeString(CLATI18n.locale) : date.toLocaleString(CLATI18n.locale);
}
function messageTime(node, time) {
  if (Number.isFinite(time) && time > 0) node.dataset.time = String(time);
  let actions=node.querySelector('.message-actions,.reader-actions');
  if(!actions) {actions=el('div','message-actions');node.append(actions);}
  let stamp = actions.querySelector('.message-time');
  if (!stamp) {
    stamp = el('time', 'message-time'); actions.append(stamp);
    // Re-evaluate the local calendar date when reading across midnight, without a timer.
    const refresh = () => { stamp.textContent = formatMessageTime(Number(node.dataset.time)); };
    node.addEventListener('pointerenter', refresh); node.addEventListener('focusin', refresh);
  }
  CLATI18n.bind(stamp, 'textContent', () => formatMessageTime(Number(node.dataset.time)));
  const date = new Date(Number(node.dataset.time));
  if (Number(node.dataset.time) > 0 && !Number.isNaN(date.getTime())) stamp.dateTime = date.toISOString();
}
function syncMessageTimes() {
  const outline = new Map(state.history.outline.map(item => [String(item.seq), item]));
  for(const node of dom.transcript.querySelectorAll('.msg'))messageTime(node,outline.get(node.dataset.seq)?.time_ms);
}
function installConversationExperience() {
  const shell = dom['composer-shell'];
  const row = shell.querySelector('.composer-row');
  row.before(dom.prompt); // The editor and bottom controls are the whole permanent composer.
  const status = el('div', 'composer-feedback'); status.hidden = true;
  status.append(dom['run-state']); shell.before(status);
  shell.querySelector('.composer-context').remove();
  shell.before(dom['suggestion-panel']);
  dom['suggestion-panel'].classList.add('round-suggestions');
  const observer = new MutationObserver(() => {
    const text = dom['run-state'].textContent;
    status.hidden = !text || ['web.running','web.task_completed_send_a_message_to_continue','web.completed_send_a_message_to_continue','web.idle','web.run_completed_send_a_message_to_continue'].includes(dom['run-state'].dataset.presentation);
  });
  observer.observe(dom['run-state'], {subtree:true,childList:true,attributes:true});
  const actions = row.querySelector('.composer-actions');
  installUsagePopover(actions);
  outputSpeed = installOutputSpeedPopover(actions);
  composerBeam = installComposerBeam(shell);
  composerBeam.setActive(Boolean(state.runActive && context.isActive()));
  installComposerPermissions();
  installModelPickerPopup();
  installComposerGoalBar();
}
let roundFollowupPanel = null;
function renderRoundFollowups(value) {
  const panel = roundFollowupPanel || (roundFollowupPanel=el('section','round-suggestions')); panel.replaceChildren();
  if (!value) { hide(panel); return; }
  panel.append(el('span', 'visually-hidden', () => experienceText('followups')));
  if (value.status === 'pending') panel.append(el('small', '', () => experienceText('generating')));
  for (const text of value.items || []) {
    const button = el('button', 'followup-choice'); button.type = 'button';
    button.append(svgIcon('sparkles'),el('span','',text));
    button.onclick = () => {
      if (state.desktopUpdateLocked || state.switching || !composerOwns(value.owner)) return;
      dom.prompt.value += (dom.prompt.value ? '\n\n' : '') + text;
      state.composerGeneration++; saveComposerText(); resizePrompt(); dom.prompt.focus();
      clearRoundFollowups();
    };
    panel.append(button);
  }
  if (value.status === 'failed') {
    panel.append(el('small', '', () => experienceText('suggest_failed')));
    const retry = el('button', 'text-action', () => experienceText('retry'));
    retry.onclick = () => void loadRoundFollowups(value.run, 'retry'); panel.append(retry);
  }
  if (value.items?.length || value.status === 'pending' || value.status === 'failed') {
    dom.transcript.append(panel); show(panel);
  } else hide(panel);
}
let followupEpoch = 0;
function clearRoundFollowups() { followupEpoch++; renderRoundFollowups(null); }
async function loadRoundFollowups(run, action = 'generate') {
  if (!builtinReady('builtin.utility_model')) { clearRoundFollowups(); return; }
  const epoch = ++followupEpoch, owner = composerScope, generation = state.selectionGeneration;
  const current = () => builtinReady('builtin.utility_model') && epoch === followupEpoch && composerOwns(owner) && generation === state.selectionGeneration && !state.runActive;
  if (action !== 'read') renderRoundFollowups({status:'pending',run,owner});
  try {
    const result = await rpc('prompt.followups', {run_id:run, action, expected_selection_generation:generation});
    if (current()) {
      renderRoundFollowups({...result, run:result.run_id || run, owner});
      if(result.status==='pending')setTimeout(()=>{if(current())void loadRoundFollowups(run,'read');},800);
    }
  } catch (_) { if (current() && action !== 'read') renderRoundFollowups({status:'failed',run,owner}); }
}
let usageEpoch = 0, usageValue = null, usageCompactionRequest = false, usageScope = null;
let usageInFlight = false, usageLastAttemptMs = 0, usageModelScope = null;
function contextUsageTone(percent, used = null, compactionThreshold = null) {
  // 优先锚定后端 ContextBudget 计算出的真实自动压缩门槛：达门槛 80% 预警，触及/越过门槛转红。
  if (Number.isFinite(used) && Number.isFinite(compactionThreshold) && compactionThreshold > 0) {
    const pressure = used / compactionThreshold;
    if (pressure >= 1) return 'critical';
    if (pressure >= 0.8) return 'warning';
    return 'normal';
  }
  if (!Number.isFinite(percent)) return 'normal';
  if (percent >= 90) return 'critical';
  if (percent >= 75) return 'warning';
  return 'normal';
}
function createContextRingSvg() {
  const ns = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(ns, 'svg');
  // 与右侧输出速率仪表盘采用完全一致的 18x18 视口、r=8.25 外径与 1.5px 描边粗细。
  svg.setAttribute('viewBox', '0 0 18 18');
  svg.setAttribute('fill', 'none');
  svg.setAttribute('stroke', 'currentColor');
  svg.setAttribute('stroke-linecap', 'round');
  svg.setAttribute('aria-hidden', 'true');
  svg.setAttribute('class', 'context-ring-svg');

  const track = document.createElementNS(ns, 'circle');
  track.setAttribute('cx', '9');
  track.setAttribute('cy', '9');
  track.setAttribute('r', '8.25');
  track.setAttribute('stroke-width', '1.5');
  track.setAttribute('stroke-opacity', '0.28');
  track.setAttribute('class', 'context-ring-track');

  const arc = document.createElementNS(ns, 'circle');
  arc.setAttribute('cx', '9');
  arc.setAttribute('cy', '9');
  arc.setAttribute('r', '8.25');
  arc.setAttribute('pathLength', '100');
  arc.setAttribute('stroke-width', '1.5');
  arc.setAttribute('stroke-dasharray', '0 100');
  arc.setAttribute('transform', 'rotate(-90 9 9)');
  arc.setAttribute('class', 'context-ring-arc');

  svg.append(track, arc);
  return { svg, arc };
}
function syncUsageTrigger() {
  if(state.switching||!state.connected)workbenchShell?.allowance?.update(null);
  const trigger = document.getElementById('context-usage');
  if (!trigger) return;
  const busy = state.compactionActive || usageCompactionRequest;
  const recommended = Boolean(usageValue?.compaction_recommended) && !state.runActive;
  trigger.classList.toggle('compaction-recommended', recommended);
  trigger.classList.toggle('compacting', busy);
  trigger.setAttribute('aria-busy', String(busy));
  trigger.disabled = busy || state.switching || state.desktopUpdateLocked;
  const used = usageValue?.context?.used, capacity = usageValue?.context?.capacity;
  const threshold = usageValue?.context?.compaction_threshold;
  const percent = Number.isFinite(used) && capacity > 0 ? used / capacity * 100 : null;
  const tone = contextUsageTone(percent, used, threshold);
  if (tone) trigger.setAttribute('data-tone', tone);
  else trigger.removeAttribute?.('data-tone');
  const key = busy ? 'compacting' : recommended && !state.runActive ? 'compact_recommended' : 'usage';
  CLATI18n.attribute(trigger,'aria-label',()=>experienceText(key));
}
function paintUsageRing(ring, percent) {
  const target = percent === null ? 0 : Math.max(0, percent);
  if (ring._targetPercent === percent && ring.hasAttribute('data-percent')) return;
  if (ring._frame) cancelAnimationFrame(ring._frame);
  const previous = Number(ring.dataset.percent);
  ring._targetPercent = percent;
  const draw = value => {
    const clamped = Math.min(100, Math.max(0, value));
    ring.style.setProperty('--usage', `${clamped * 3.6}deg`);
    ring.dataset.percent = String(value);
    if (ring._arc) {
      ring._arc.style.opacity = percent === null || clamped <= 0 ? '0' : '1';
      ring._arc.setAttribute('stroke-dasharray', `${clamped.toFixed(1)} 100`);
    }
  };
  ring.classList.toggle('unknown', percent === null);
  if (percent === null || !Number.isFinite(previous) || matchMedia('(prefers-reduced-motion: reduce)').matches) { draw(target); return; }
  const start = performance.now();
  const step = now => {
    const progress = Math.min(1, (now - start) / 650);
    draw(previous + (target - previous) * (1 - (1 - progress) ** 3));
    if (progress < 1) ring._frame = requestAnimationFrame(step);
  };
  ring._frame = requestAnimationFrame(step);
}
function positionUsagePopover(popup, trigger, alignment = 'center') {
  if (popup.classList.contains('hidden')) return;
  const anchor = trigger.getBoundingClientRect(), inset = 12;
  const bounds = dom['composer-shell'].getBoundingClientRect();
  if (popup.id === 'model-picker') alignment = 'composer-end';
  // The model picker follows the composer right edge, not the trigger center.
  // Shrink to its shell before measuring; never spill beyond that edge on mobile.
  if (alignment === 'composer-end') {
    popup.style.maxWidth = `${Math.max(0, Math.min(bounds.width, innerWidth))}px`;
  }
  const desired = alignment === 'left' ? bounds.left
    : alignment === 'right' || alignment === 'composer-end' ? bounds.right - popup.offsetWidth
    : anchor.left + (anchor.width - popup.offsetWidth) / 2;
  const left = alignment === 'composer-end'
    ? Math.max(0, Math.min(desired, innerWidth - popup.offsetWidth))
    : Math.max(inset, Math.min(desired, innerWidth - popup.offsetWidth - inset));
  popup.style.left = `${left}px`;
  popup.style.bottom = `${innerHeight - anchor.top + 12}px`;
  // 2026-12-05 负责人令：0.65 在小尺寸笔记本屏上不够（列表出滚动条），
  // 提到 0.75；大屏上本就取上方空间项，不受影响。
  popup.style.maxHeight = `${Math.max(0, Math.min(innerHeight * .75, anchor.top - 24))}px`;
}
function installUsagePopover(actions) {
  const seat = el('div', 'usage-seat');
  const trigger = el('button', 'icon-button usage-trigger'); trigger.type = 'button'; trigger.id = 'context-usage';
  trigger.setAttribute('aria-expanded','false'); trigger.setAttribute('aria-haspopup','dialog');
  CLATI18n.attribute(trigger,'aria-label',() => experienceText('usage'));
  const ring = el('span', 'context-ring');
  const ringSvg = createContextRingSvg();
  ring._arc = ringSvg.arc;
  ring.append(ringSvg.svg);
  trigger.append(ring);
  const popup = el('section','usage-popover context-usage-popover hidden'); popup.setAttribute('role','dialog');
  CLATI18n.attribute(popup,'aria-label',() => experienceText('usage'));
  seat.append(trigger,popup); actions.prepend(seat);
  const popover = attachComposerPopup(seat,trigger,popup,()=>{
    renderUsage(popup,ring);
    const shouldRetry = !usageValue || usageValue.unavailable || usageValue.allowance?.status === 'loading';
    if (shouldRetry && !usageInFlight && state.connected && !state.switching && Date.now() - usageLastAttemptMs >= 1500) {
      void refreshUsage();
    }
  },'center',{hover:true});
  trigger.onclick = popover.toggle;
  CLATI18n.onChange(()=>{ renderUsage(popup,ring); syncUsageTrigger(); });
  syncUsageTrigger();
}
async function refreshUsage() {
  const epoch=++usageEpoch;
  usageInFlight = true;
  usageLastAttemptMs = Date.now();
  const generation=state.selectionGeneration;
  // 若 workbench 快照停留在旧选区代数（如重连/切换后 onSubscribed 先于 workbench.info 到达），
  // 以实时权威 state.sessionId 为准，避免使用过期快照导致响应被误丢弃。
  const staleWorkbench = Boolean(
    state.workbench && Number.isSafeInteger(state.workbench.selection_generation)
      && state.workbench.selection_generation !== generation
  );
  const effectiveWorkbench = staleWorkbench ? null : state.workbench;
  const session=effectiveWorkbench?.session ? effectiveWorkbench.session.id || null : state.sessionId;
  const sessionScope = JSON.stringify([session, generation]);
  const modelKey = effectiveWorkbench?.model ? JSON.stringify(effectiveWorkbench.model) : null;
  const sessionChanged = sessionScope !== usageScope;
  // 冷启动首次从 null 填充 model 快照时，若已有当前会话的有效统计，不擦白重绘成 loading；
  // 真正的会话切换或从旧模型切换到新模型时才清空旧值并重绘圆环。
  const modelSwitched = modelKey !== null && usageModelScope !== null && modelKey !== usageModelScope;
  if (sessionChanged || modelSwitched) {
    usageScope = sessionScope;
    usageModelScope = modelKey;
    const ring=document.querySelector('.context-ring');
    if(ring){if(ring._frame)cancelAnimationFrame(ring._frame);ring.removeAttribute('data-percent');ring._targetPercent=undefined;}
    usageValue=null;workbenchShell?.allowance?.update(null);
  } else if (modelKey !== null && usageModelScope === null) {
    usageModelScope = modelKey;
  }
  const pendingPopup=document.querySelector('.context-usage-popover'), pendingRing=document.querySelector('.context-ring');
  if(pendingPopup&&pendingRing)renderUsage(pendingPopup,pendingRing);
  try {
    const value=await rpc('conversation.stats',{});
    if(epoch!==usageEpoch || session!==state.sessionId || generation!==state.selectionGeneration)return;
    usageValue=value;
    outputSpeed?.hydrate(session, value?.output_speed);
  } catch (_) {
    if(epoch===usageEpoch)usageValue={unavailable:true};
  } finally {
    if(epoch===usageEpoch)usageInFlight=false;
  }
  workbenchShell?.allowance?.update(usageValue);
  const popup=document.querySelector('.context-usage-popover'),ring=document.querySelector('.context-ring');
  if(popup&&ring)renderUsage(popup,ring);
}
async function requestUsageCompaction() {
  if (usageCompactionRequest || state.runActive || state.compactionActive || state.switching || state.desktopUpdateLocked) return;
  activeComposerPopup?.close(); usageCompactionRequest = true; syncUsageTrigger();
  try { await compactCurrentSession(); }
  finally { usageCompactionRequest = false; syncUsageTrigger(); }
}
function contextUsageParts({used, capacity, breakdown}) {
  const parts = [];
  if (breakdown) {
    const group = (key, fields) => {
      const children = fields.map(field => ({key:field, count:breakdown[field]})).filter(item => item.count > 0);
      const count = children.reduce((sum, child) => sum + child.count, 0);
      if (count) parts.push({key, count, children});
    };
    const {history, image_tokens} = breakdown;
    if (history > 0) {
      // Retained images already contribute to history. Memory is measured in bytes.
      const children = image_tokens > 0 && image_tokens <= history ? [
        {key:'messages_text', count:history - image_tokens}, {key:'image_tokens', count:image_tokens},
      ] : [];
      parts.push({key:'messages', count:history, children});
    }
    group('system', ['base_prompt','plan_policy','goal_policy','task_policy']);
    for (const key of ['tool_schemas','project_instructions']) {
      if (breakdown[key] > 0) parts.push({key, count:breakdown[key]});
    }
    group('skills', ['skill_catalog','invoked_skill']);
    if (breakdown.runtime_context > 0) parts.push({key:'runtime_context', count:breakdown.runtime_context});
  }
  const accounted = parts.reduce((sum, part) => sum + part.count, 0);
  // Calibration can put the total below the sum of local component estimates.
  if (!parts.length || accounted > used) {
    parts.length = 0;
    parts.push({key:'used', count:used});
  } else if (accounted < used) parts.push({key:'other', count:used - accounted});
  if (capacity > 0) parts.push({key:'remaining', count:Math.max(0, capacity - used)});
  return parts;
}
function requestCacheParts(request) {
  const input = request?.input_tokens, cached = request?.cached_input_tokens;
  if (!Number.isFinite(input) || input <= 0 || !Number.isFinite(cached) || cached < 0 || cached > input) return [];
  return [{key:'reused', count:cached}, {key:'fresh', count:input - cached}];
}
function usagePartLabel(key) {
  return ['messages','messages_text','system','other','remaining','reused','fresh','used'].includes(key)
    ? experienceText('usage_' + key) : CLATI18n.msg('context.' + key);
}
function usageDisclosure(key, summary, opened) {
  const details = el('details','usage-disclosure');
  details.dataset.part = key;
  details.open = opened.has(key);
  summary.tabIndex = 0;
  details.append(summary);
  return details;
}
function renderUsageParts(parent, parts, denominator, opened) {
  const bar = el('div','usage-bar');
  bar.setAttribute('aria-hidden','true');
  if (denominator > 0) parent.append(bar);
  for (const {key, count, children} of parts) {
    const share = denominator > 0 ? count / denominator * 100 : null;
    if (share > 0) {
      const segment = el('span','usage-color');
      segment.dataset.part = key;
      segment.style.width = share + '%';
      bar.append(segment);
    }
    const expandable = children?.length > 0;
    const row = el(expandable ? 'summary' : 'div','usage-part');
    const mark = el('span','usage-color');
    mark.dataset.part = key;
    const amount = el('span','usage-count', count >= 1000 ? (count / 1000).toFixed(1) + 'k' : String(count));
    amount.title = count.toLocaleString(CLATI18n.locale);
    row.append(mark, el('span','usage-label',()=>usagePartLabel(key)), amount);
    if (share !== null) row.append(el('span','usage-share', share.toFixed(1) + '%'));
    if (!expandable) { parent.append(row); continue; }
    const details = usageDisclosure(key, row, opened);
    for (const child of children) {
      const sub = el('div','usage-row');
      sub.append(el('span','',()=>usagePartLabel(child.key)), el('span','',child.count.toLocaleString(CLATI18n.locale)));
      details.append(sub);
    }
    parent.append(details);
  }
}
function renderUsage(popup,ring) {
  const value = usageValue, context = value?.context;
  const {used, capacity} = context || {};
  const percent = Number.isFinite(used) && capacity > 0 ? used / capacity * 100 : null;
  if (value !== null || !ring.hasAttribute('data-percent')) paintUsageRing(ring,percent);
  syncUsageTrigger();
  const opened = new Set([...popup.querySelectorAll('details[open]')].map(node => node.dataset.part));
  const focus = document.activeElement?.closest('.context-usage-popover details')?.dataset.part;
  popup.replaceChildren();
  const head = el('div','usage-heading');
  head.append(el('span','',()=>experienceText('usage_window')));
  const count = value?.compaction_count;
  if (count > 0) head.append(el('span','usage-badge',()=>experienceText('usage_compactions',{count})));
  popup.append(head);
  const total = el('div','usage-total');
  const counts = context ? used.toLocaleString(CLATI18n.locale) + ' / ' +
    (capacity > 0 ? capacity.toLocaleString(CLATI18n.locale) : experienceText('capacity_unknown'))
    : experienceText(value === null ? 'loading' : 'unavailable');
  total.append(el('strong','',()=>percent === null ? experienceText('context') :
    experienceText('usage_percent',{percent:percent.toFixed(1)})), el('span','',counts));
  popup.append(total);
  if (context) {
    const parts = contextUsageParts(context);
    if (capacity > 0 || parts[0].key !== 'used') renderUsageParts(popup, parts, capacity, opened);
  }
  if (value?.compaction_recommended) {
    const compact = el('button', 'text-action usage-compact', () => experienceText('compact'));
    compact.type = 'button'; compact.disabled = state.runActive || state.compactionActive || usageCompactionRequest || state.switching || state.desktopUpdateLocked;
    CLATI18n.attribute(compact, 'title', () => experienceText('compact_recommended'));
    compact.onclick = requestUsageCompaction;
    popup.append(compact);
  }
  const cache = requestCacheParts(value?.last_request);
  if (cache.length) {
    const section = el('div','usage-cache');
    const heading = el('div','usage-heading');
    heading.append(el('span','',()=>experienceText('last_request')));
    const model = value.last_request.model;
    if (model && model !== state.workbench?.model?.model) heading.append(el('span','',model));
    section.append(heading);
    renderUsageParts(section, cache, value.last_request.input_tokens, opened);
    popup.append(section);
  }
  if (value && !value.unavailable) {
    const details = usageDisclosure('totals',el('summary','usage-label',()=>experienceText('usage_details')),opened);
    renderUsageTotals(details, value);
    popup.append(details);
  }
  if (focus) popup.querySelector('details[data-part="' + focus + '"] > summary')?.focus({preventScroll:true});
}
function renderUsageTotals(popup, value) {
  const row = (label, text) => rowText(() => experienceText(label), text);
  // 已渲染好的标签文本（额度窗口行复用 rail-allowance 的 railWindowLabel
  // 分类：5 小时额度/每周额度/每月额度），不经 experienceText。
  const rowText=(label,text) => { const node=el('div','usage-row');node.append(el('span','',label),el('span','',text));popup.append(node); };
  const currentModel = state.workbench?.model?.model || '';
  // 累计区块二选一：当前模型已有路由累计时只展示 route，仅在切到尚无请求的新模型时由 session 接管，
  // 避免同时竖排两份相似的 4 行累计表把弹框撑出滚动条。
  const usageSections = [
    ['last_request', 'last_request'],
    value?.route ? ['route', 'route'] : ['session', 'session'],
  ];
  for(const [scope,key] of usageSections) {
    const usage=value?.[scope];if(!usage)continue;
    popup.append(el('h3','',()=>experienceText(key)));
    // 切换模型后若最近一次请求来自原模型，显式标出模型名，既保留信息又杜绝串台误解。
    if (scope === 'last_request' && usage.model && currentModel && usage.model !== currentModel) {
      row('source_model', usage.model);
    }
    for(const [field,label] of [['input_tokens','input'],['output_tokens','output'],['cached_input_tokens','cached']]) {
      if(usage[field]!=null)row(label,Number(usage[field]).toLocaleString(CLATI18n.locale));
    }
    const cacheBase = usage.cache_rate_input_tokens ?? usage.input_tokens;
    if(cacheBase>0 && usage.cached_input_tokens!=null){
      const rate=Math.max(0,Math.min(100,100*usage.cached_input_tokens/cacheBase));
      row('cache_rate',rate.toFixed(1)+'%');
    }
  }
  const quota=value?.allowance;
  popup.append(el('h3','',()=>experienceText('allowance')));
  if(quota?.status==='available') {
    for(const item of quota.items){
      if(item.kind==='money'){row('wallet',`${item.value} ${item.unit || experienceText('unit_unknown')}`.trim());continue;}
      const window=railWindowLabel(Number(item.window_hours),(key,args)=>CLATI18n.t('rail.'+key,args));
      rowText(window,`${item.value} ${item.unit || experienceText('unit_unknown')}`.trim());
    }
  } else row('status',experienceText(quota?.status || 'unavailable'));
  if(quota?.updated_at)row('updated',new Date(quota.updated_at).toLocaleString(CLATI18n.locale));
}
