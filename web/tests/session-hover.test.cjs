const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

function fixture() {
  const timers = new Map(), requests = [], shown = [];
  const scope = {
    setTimeout(fn) { timers.set(fn, fn); return fn; },
    clearTimeout(fn) { timers.delete(fn); },
    CLATI18n: {locale: 'zh-Hans', t: (key, args) => args?.time || args?.state || key},
  };
  vm.runInNewContext(fs.readFileSync('web/session-hover.js', 'utf8'), scope);
  const preview = scope.sessionHoverIntent(
    target => new Promise(resolve => requests.push({target, resolve})),
    (target, detail) => shown.push([target, detail]),
    () => shown.push(null),
  );
  const tick = () => { for (const fn of timers.keys()) { timers.delete(fn); fn(); } };
  return {preview, requests, shown, tick, timerText:scope.sessionTimerText, scope};
}

test('a passing pointer never reads history and a late reply cannot cross projects', async () => {
  const {preview, requests, shown, tick} = fixture();
  const a = {project:'a', id:'shared'}, b = {project:'b', id:'shared'};
  preview.enter(a);
  preview.leave();
  tick();
  assert.equal(requests.length, 0);
  preview.enter(a);
  tick();
  assert.deepEqual(shown.at(-1), [a, null]);
  preview.enter(b);
  tick();
  requests[1].resolve({excerpt:'B'});
  await new Promise(setImmediate);
  requests[0].resolve({excerpt:'A'});
  await new Promise(setImmediate);
  assert.deepEqual(shown.at(-1), [b, {excerpt:'B'}]);
});

test('dismissal invalidates a pending excerpt and keyboard focus needs no hover delay', async () => {
  const {preview, requests, shown} = fixture();
  const target = {};
  preview.enter(target, true);
  assert.deepEqual(shown.at(-1), [target, null]);
  preview.leave();
  requests[0].resolve({excerpt:'late'});
  await new Promise(setImmediate);
  assert.equal(shown.at(-1), null);
});

test('metadata arrives even without an excerpt and is ignored after a project change', async () => {
  const {preview, requests, shown, tick} = fixture();
  const a = {id:'same', project:'A'}, b = {id:'same', project:'B'};
  preview.enter(a); tick();
  preview.enter(b); tick();
  const detail = {environment:'worktree', detached:true, schedule:{state:'enabled', next_at:123}};
  requests[1].resolve(detail);
  requests[0].resolve({environment:'local',branch:'old', excerpt:'stale'});
  await new Promise(setImmediate);
  assert.deepEqual(shown.at(-1), [b, detail]);
});

test('timers use local calendar days and never announce stale or suspended times as upcoming', () => {
  const {timerText} = fixture();
  const now = new Date(2026, 11, 31, 21);
  const show = (date, state='enabled') => timerText({state, next_at:date.getTime()}, now);
  const day = value => new Intl.RelativeTimeFormat('zh-Hans', {numeric:'auto'}).format(value, 'day');
  assert.equal(show(new Date(2026, 11, 31, 22, 32)), day(0) + ' 22:32');
  assert.equal(show(new Date(2027, 0, 1, 0, 3)), day(1) + ' 00:03');
  assert.match(show(new Date(2027, 0, 2, 9)), /2027/);
  assert.equal(show(now), 'web.session_preview_due');
  assert.equal(show(now, 'paused'), 'schedule.paused');
  assert.equal(show(now, 'blocked'), 'web.session_preview_blocked');
  assert.equal(timerText(null, now), '');
});

test('reusing the card replaces checkout and timer data even when the session has no saved text', () => {
  const {scope} = fixture();
  const node = () => ({
    children:[], append(...nodes) { this.children.push(...nodes); },
    replaceChildren(...nodes) { this.children = nodes; },
    get text() { return this.textContent || this.children.map(child => child.text).join(' '); },
  });
  scope.document = {createElement:node};
  const card = node();
  const target = {
    row:{title:'example'}, session:{title:'session', created_at_ms:1000},
    link:{parentElement:{querySelector:() => null}},
  };
  const render = detail => scope.renderSessionHover(card, {...target, detail}, node);
  render({environment:'worktree', branch:'topic/one', schedule:{state:'paused'}});
  assert.ok(card.text.includes('web.session_preview_worktree'));
  assert.ok(card.text.includes('topic/one'));
  assert.ok(card.text.includes('schedule.paused'));
  assert.ok(!card.text.includes('web.session_preview_created'));
  render({environment:'local', detached:true});
  assert.ok(card.text.includes('web.session_preview_local'));
  assert.ok(card.text.includes('dev.detached'));
  assert.ok(card.text.includes('web.session_preview_created'));
  assert.ok(!card.text.includes('topic/one') && !card.text.includes('schedule.paused'));
  render({environment:'local'});
  assert.ok(!card.text.includes('dev.detached'));
});
