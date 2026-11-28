const {test} = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

function preview() {
  const queue = new Map(), requests = [];
  let clock = 0, sequence = 0;
  let scope = { project: '/one', session: 'one', key: 'one' };
  let image;
  const context = {
    performance: { now: () => clock },
    setTimeout(callback, ms) {
      queue.set(++sequence, { callback, at: clock + ms });
      return sequence;
    },
    clearTimeout(id) { queue.delete(id); },
  };
  vm.runInNewContext(fs.readFileSync('web/computer-use-preview.js', 'utf8'), context);
  const sync = context.createComputerUsePreview({
    eligible: () => scope,
    read: request => new Promise(resolve => requests.push({ request, resolve })),
    show: jpeg => { image = jpeg; },
    clear: () => { image = undefined; },
  });
  return {
    sync, requests, image: () => image,
    select(session) {
      scope = session ? { project: '/one', session, key: session } : null;
      sync();
    },
    advance(ms) {
      clock += ms;
      for (const [id, timer] of [...queue]) {
        if (timer.at > clock || !queue.delete(id)) continue;
        timer.callback();
      }
    },
  };
}

test('preview vanishes when the last activity expires, even with a read pending', async () => {
  const h = preview();
  h.sync();
  h.requests[0].resolve({ operation: 'host/1', jpeg: 'frame', recentMs: 750 });
  await new Promise(setImmediate);
  assert.equal(h.image(), 'frame');
  h.advance(350);
  assert.equal(h.requests[1].request.previous, 'host/1');
  h.advance(400);
  assert.equal(h.image(), undefined);
  h.requests[1].resolve(null);
  await new Promise(setImmediate);
  assert.equal(h.image(), undefined);
});

test('switching conversations discards in-flight screenshots and ending the turn clears the card', async () => {
  const h = preview();
  h.sync();
  h.select('two');
  h.requests[0].resolve({ operation: 'host/1', jpeg: 'old' });
  await new Promise(setImmediate);
  assert.equal(h.image(), undefined);
  assert.equal(h.requests[1].request.session, 'two');
  h.requests[1].resolve({ operation: 'host/2', jpeg: 'current' });
  await new Promise(setImmediate);
  assert.equal(h.image(), 'current');
  h.select(null);
  assert.equal(h.image(), undefined);
});

test('a running conversation clears its screenshot after Computer Use stops', async () => {
  const h = preview();
  h.sync();
  h.requests[0].resolve({ operation: 'host/1', jpeg: 'frame' });
  await new Promise(setImmediate);
  assert.equal(h.image(), 'frame');
  h.advance(350);
  h.requests[1].resolve(null);
  await new Promise(setImmediate);
  assert.equal(h.image(), undefined);
});
