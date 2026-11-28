const {test} = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

function preview() {
  const queue = new Map(), requests = [], stops = [];
  let clock = 0, sequence = 0, viewers = 0;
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
  const {sync} = context.createComputerUsePreview({
    eligible: () => scope,
    makeViewer: () => 'viewer-' + ++viewers,
    read: request => {
      if (request.action === 'stop') { stops.push(request); return Promise.resolve(null); }
      return new Promise(resolve => requests.push({ request, resolve }));
    },
    show: jpeg => { image = jpeg; },
    clear: () => { image = undefined; },
  });
  return {
    sync, requests, stops, image: () => image,
    select(session, dismiss = false) {
      scope = session ? { project: '/one', session, key: session } : null;
      sync(dismiss);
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
  h.requests[0].resolve({ serial: 1, jpeg: 'frame', validMs: 750 });
  await new Promise(setImmediate);
  assert.equal(h.image(), 'frame');
  h.advance(50);
  assert.equal(h.requests[1].request.previous, 1);
  h.advance(700);
  assert.equal(h.image(), undefined);
  h.requests[1].resolve(null);
  await new Promise(setImmediate);
  assert.equal(h.image(), undefined);
});

test('switching conversations discards in-flight frames and ending the turn clears the card', async () => {
  const h = preview();
  h.sync();
  h.select('two');
  h.requests[0].resolve({ serial: 1, jpeg: 'old', validMs: 500 });
  await new Promise(setImmediate);
  assert.equal(h.image(), undefined);
  assert.equal(h.requests[1].request.session, 'two');
  h.requests[1].resolve({ serial: 2, jpeg: 'current', validMs: 500 });
  await new Promise(setImmediate);
  assert.equal(h.image(), 'current');
  h.select(null);
  assert.equal(h.image(), undefined);
});

test('a running conversation clears the live view after Computer Use stops', async () => {
  const h = preview();
  h.sync();
  h.requests[0].resolve({ serial: 1, jpeg: 'frame', validMs: 500 });
  await new Promise(setImmediate);
  assert.equal(h.image(), 'frame');
  h.advance(50);
  h.requests[1].resolve(null);
  await new Promise(setImmediate);
  assert.equal(h.image(), undefined);
});

test('the same activity renders multiple frames and stopping sharing releases only that viewer', async () => {
  const h = preview();
  h.sync();
  h.requests[0].resolve({ serial: 1, jpeg: 'first frame', validMs: 500 });
  await new Promise(setImmediate);
  assert.equal(h.image(), 'first frame');
  h.advance(50);
  assert.equal(h.requests[1].request.viewer, h.requests[0].request.viewer);
  h.requests[1].resolve({ serial: 2, jpeg: 'next frame', validMs: 500 });
  await new Promise(setImmediate);
  assert.equal(h.image(), 'next frame');
  h.select(null, true);
  assert.equal(h.image(), undefined);
  assert.equal(h.stops.length, 1);
  assert.equal(h.stops[0].viewer, h.requests[0].request.viewer);
  assert.equal(h.stops[0].dismiss, true);
});
