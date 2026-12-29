// One transient preview for the entire project tree. No persistent copy of message text.
function sessionHoverIntent(read, show, hide) {
  let current, timer;
  function leave() {
    clearTimeout(timer);
    current = null;
    hide();
  }
  function enter(target, immediate = false) {
    leave();
    const ticket = current = {};
    async function open() {
      if (current !== ticket) return;
      if (show(target, null) === false) return;
      try {
        const reply = await read(target);
        if (current === ticket && reply) show(target, reply);
      } catch { /* The list metadata is sufficient for an older Host or missing checkpoint. */ }
    }
    if (immediate) void open();
    else timer = setTimeout(open, 360);
  }
  return {enter, leave};
}

function sessionActivityTime(ms) {
  if (!(ms > 0) || !Number.isFinite(new Date(ms).getTime())) return '';
  const seconds = Math.floor((Date.now() - ms) / 1000);
  if (seconds < 60) return CLATI18n.t('web.session_preview_now');
  const format = new Intl.RelativeTimeFormat(CLATI18n.locale);
  for (const [unit, duration] of [['day',86400], ['hour',3600], ['minute',60]]) {
    if (seconds >= duration) return format.format(-Math.floor(seconds / duration), unit);
  }
}

function sessionTimerText(timer, now = new Date()) {
  if (!timer) return '';
  const at = new Date(timer.next_at);
  const locale = CLATI18n.locale;
  if (timer.state === 'enabled' && Number.isFinite(timer.next_at) && Number.isFinite(at.getTime())) {
    if (at <= now) return CLATI18n.t('web.session_preview_timer', {state:CLATI18n.t('web.session_preview_due')});
    const tomorrow = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1);
    const day = [now, tomorrow].findIndex(date => date.toDateString() === at.toDateString());
    let time;
    if (day >= 0) {
      const label = new Intl.RelativeTimeFormat(locale, {numeric:'auto'}).format(day, 'day');
      time = label + ' ' + at.toLocaleTimeString(locale, {hour:'2-digit', minute:'2-digit', hourCycle:'h23'});
    } else {
      time = at.toLocaleString(locale, {dateStyle:'medium', timeStyle:'short'});
    }
    return CLATI18n.t('web.session_preview_next', {time});
  }
  const key = {
    enabled:'schedule.enabled', paused:'schedule.paused', draft:'schedule.draft',
    blocked:'web.session_preview_blocked', ended:'web.session_preview_ended',
  }[timer.state];
  return key ? CLATI18n.t('web.session_preview_timer', {state:CLATI18n.t(key)}) : '';
}

function renderSessionHover(card, target, icon) {
  const {row, session, link} = target;
  const info = target.detail || {};
  const element = (tag, value) => {
    const node = document.createElement(tag);
    if (value) node.textContent = value;
    return node;
  };
  const title = session.title || CLATI18n.t('web.untitled_session');
  const heading = element('header');
  heading.append(element('strong', title), element('time', sessionActivityTime(session.last_activity_ms)));
  card.replaceChildren(heading);
  const text = (info.excerpt || '').replace(/\s+/g, ' ').trim();
  if (text && text !== title.trim()) card.append(element('p', text));
  const details = element('footer');
  function detail(name, value) {
    const line = element('div');
    line.append(icon(name), element('span', value));
    details.append(line);
  }
  detail('folder', row.title || row.root);
  if (info.environment === 'local') detail('monitor-pointer', CLATI18n.t('web.session_preview_local'));
  if (info.environment === 'worktree') detail('monitor-pointer', CLATI18n.t('web.session_preview_worktree'));
  if (info.detached || info.branch) detail('branch', info.detached ? CLATI18n.t('dev.detached') : info.branch);
  detail('chat', CLATI18n.t('web.dynamic_value_turns_value_messages', {
    value1: session.turns || 0, value2: session.message_count || 0,
  }));
  const running = link.parentElement.querySelector('.session-running');
  if (running) detail('activity-log', running.getAttribute('aria-label'));
  const timer = sessionTimerText(info.schedule);
  if (timer) detail('clock', timer);
  else if (!running && session.created_at_ms > 0 && Number.isFinite(new Date(session.created_at_ms).getTime())) {
    const date = new Date(session.created_at_ms).toLocaleString(CLATI18n.locale, {dateStyle:'medium', timeStyle:'short'});
    detail('clock', CLATI18n.t('web.session_preview_created', {date}));
  }
  card.append(details);
}

function positionSessionHover(card, link) {
  const rect = link.parentElement.getBoundingClientRect();
  const {width, height} = card.getBoundingClientRect();
  const fit = (pos, size, limit) => Math.max(8, Math.min(pos, limit - size - 8));
  const beside = rect.right + 4 + width <= innerWidth - 8;
  const below = rect.bottom + 6 + height <= innerHeight - 8;
  const left = beside ? rect.right + 4 : rect.left;
  const top = beside ? rect.top - 6 : below ? rect.bottom + 6 : rect.top - height - 6;
  card.style.left = fit(left, width, innerWidth) + 'px';
  card.style.top = fit(top, height, innerHeight) + 'px';
}

function installSessionHover(host, request) {
  const groups = new WeakMap();
  const card = document.createElement('div');
  card.id = 'session-hover';
  card.setAttribute('role', 'tooltip');
  let active;
  function hide() {
    active?.link.removeAttribute('aria-describedby');
    active = null;
    card.remove();
    card.replaceChildren();
  }
  function refresh() {
    if (!active) return;
    const {link} = active;
    if (!link.isConnected || !link.getClientRects().length) {
      intent.leave();
      return false;
    }
    renderSessionHover(card, active, host.icon);
    if (!card.isConnected) document.body.append(card);
    link.setAttribute('aria-describedby', card.id);
    positionSessionHover(card, link);
  }
  const intent = sessionHoverIntent(
    ({row,session}) => row.project_id && request('workspace.session_preview', {
      projectId:row.project_id, sessionId:session.id,
    }),
    (target, detail) => { active = {...target, detail}; return refresh(); },
    hide,
  );
  const selector = '#project-directory .session-item';
  function enter(event, keyboard) {
    const link = event.target.closest?.(selector);
    if (!link || link.disabled || link.contains(event.relatedTarget)) return;
    if (keyboard && !link.matches(':focus-visible')) return;
    const group = groups.get(link.closest('.project-group'));
    const session = group?.source?.find(item => item.id === link.parentElement.dataset.sessionId);
    if (session) intent.enter({link, row:group.row, session}, keyboard);
  }
  function leave(event) {
    const link = event.target.closest?.(selector);
    if (link && !link.contains(event.relatedTarget)) intent.leave();
  }
  document.addEventListener('pointerover', event => {
    if (event.pointerType !== 'touch' && !event.buttons) enter(event, false);
  });
  document.addEventListener('pointerout', leave);
  document.addEventListener('focusin', event => enter(event, true));
  document.addEventListener('focusout', leave);
  document.addEventListener('keydown', event => { if (event.key === 'Escape') intent.leave(); });
  document.addEventListener('scroll', event => {
    if (event.target === document || event.target.closest?.('#sidebar')) intent.leave();
  }, true);
  for (const type of ['pointerdown', 'click', 'contextmenu', 'dragstart', 'visibilitychange']) {
    document.addEventListener(type, intent.leave, true);
  }
  for (const type of ['blur', 'resize', 'clat:project-activated']) window.addEventListener(type, intent.leave);
  CLATI18n.onChange(refresh);
  return {groups, refresh};
}
