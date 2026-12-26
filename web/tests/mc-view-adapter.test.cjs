const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const scope = {};
vm.runInNewContext(fs.readFileSync('web/mc-view-adapter.js', 'utf8'), scope);
const { mcRouteStatus, mcViewIntent } = scope;
const L = key => Object.freeze({ key });
const labels = { workspace: L('local'), open: L('details'), status: L, accessible: L };
const base = Object.freeze({ version: 1, subject: 'ref-A', revision: 'v7', busy: false });
const event = (kind, subject, id) => ({ kind, subject, revision: 'v7', id });

test('UI-1 B1 keeps independent route subjects and rejects stale attention', () => {
  const active_run = Object.freeze({ prompt_rpc_id: 'r', turn_target: 'r:1' });
  const route = Object.freeze({ route_id: 'ref-A', active_run, approval_pending: true });
  const a = mcRouteStatus(route, 'v7', labels);
  const b = mcRouteStatus({ route_id: 'ref-B', active_run }, 'v7', labels);
  const open = event('attention', 'ref-A', 'open');
  assert.equal(a.state, 'approval');
  assert.equal(b.state, 'running');
  assert.equal(a.actions[0].label, labels.open);
  assert.deepEqual({ ...mcViewIntent('attention', a, open) }, open);
  for (const view of [b, mcRouteStatus(route, 'v8', labels), { ...a, state: 'offline' },
    mcRouteStatus({ ...route, active_run: null }, 'v7', labels)]) {
    assert.equal(mcViewIntent('attention', view, open), null);
  }
});

test('UI-1 B2 accepts only a unique enabled option on the same draft', () => {
  const opt = Object.freeze({ id: 'opt1', type: 'new', label: L('isolated'), enabled: true });
  const options = Object.freeze([{ id: 'opt0', type: 'local', enabled: true }, opt,
    { id: 'opt2', type: 'existing', enabled: false }]);
  const draft = Object.freeze({ ...base, subject: 'draft-X', selected: 'opt0', options });
  const choose = event('choose', 'draft-X', 'opt1');
  assert.deepEqual({ ...mcViewIntent('choose', draft, choose) }, choose);
  assert.equal(draft.selected, 'opt0');
  assert.equal(mcViewIntent('choose', draft, { ...choose, id: 'opt2' }), null);
  assert.equal(mcViewIntent('choose', { ...draft, options: [...options, opt] }, choose), null);
});

test('UI-1 B3 preserves review conflicts and in-flight locks', () => {
  const card = Object.freeze({ ...base, subject: 'result-C', actions: Object.freeze([
    { id: 'diff', enabled: true }, { id: 'bringBack', enabled: false, hint: L('reviewConflict') },
  ]) });
  const diff = event('review', 'result-C', 'diff');
  assert.deepEqual({ ...mcViewIntent('review', card, diff) }, diff);
  assert.equal(mcViewIntent('review', card, { ...diff, id: 'bringBack' }), null);
  assert.equal(mcViewIntent('review', { ...card, busy: true }, diff), null);
});
