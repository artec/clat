// UI-1. The caller supplies localized labels and a fresh view revision.
// Routes are opaque and specific to one Host lifetime.
function mcRouteStatus(route, revision, labels, busy = false) {
  if (!route || typeof route.route_id !== 'string' || !route.route_id.trim() ||
      typeof revision !== 'string' || !revision.trim()) return null;
  const active = route.active_run;
  let state = 'offline';
  if (active === null) state = 'idle';
  else if (typeof active?.prompt_rpc_id === 'string' && active.prompt_rpc_id &&
           (active.turn_target == null || typeof active.turn_target === 'string')) {
    if (route.approval_pending === true) state = 'approval';
    else if (route.question_pending === true) state = 'question';
    else state = !active.turn_target || active.turn_target.endsWith(':0') ? 'starting' : 'running';
  }
  const attention = state === 'approval' || state === 'question';
  return Object.freeze({
    version: 1, subject: route.route_id, revision, busy, state,
    workspace: labels.workspace, status: labels.status(state),
    accessible: labels.accessible(state, route.route_id),
    actions: Object.freeze(attention ? [
      Object.freeze({ id: 'open', label: labels.open, enabled: !busy }),
    ] : []),
  });
}

// Return only an intent. Navigation, permissions and execution belong to
// the owning controller, which must revalidate against the current Host.
function mcViewIntent(kind, current, event) {
  if (current?.version !== 1 || current.busy !== false || event?.kind !== kind ||
      typeof current.subject !== 'string' || !current.subject.trim() ||
      typeof current.revision !== 'string' || !current.revision.trim() ||
      event.subject !== current.subject || event.revision !== current.revision ||
      typeof event.id !== 'string' || !event.id.trim()) return null;
  if (kind === 'attention') {
    if (!['approval', 'question'].includes(current.state) || event.id !== 'open') return null;
  } else if (kind === 'review') {
    if (!['diff', 'directory', 'branch', 'bringBack', 'cleanup'].includes(event.id)) return null;
  } else if (kind !== 'choose') return null;
  const list = kind === 'choose' ? current.options : current.actions;
  if (!Array.isArray(list)) return null;
  const matches = list.filter(item => item?.id === event.id);
  if (matches.length !== 1 || matches[0].enabled !== true) return null;
  if (kind === 'choose' && !['local', 'new', 'existing'].includes(matches[0].type)) return null;
  return Object.freeze({ kind, subject: current.subject, revision: current.revision, id: event.id });
}
