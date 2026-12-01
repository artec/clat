const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

function makeNode(tag) {
  const attrs = new Map();
  const node = {
    tag,
    className: '',
    dataset: {},
    style: {},
    children: [],
    parent: null,
    setAttribute(k, v) { attrs.set(k, String(v)); },
    getAttribute(k) { return attrs.get(k) ?? null; },
    appendChild(child) { child.parent = node; node.children.push(child); return child; },
    remove() {
      const i = node.parent?.children.indexOf(node) ?? -1;
      if (i >= 0) node.parent.children.splice(i, 1);
      node.parent = null;
    },
    getContext() { return null; }, // 模拟无 WebGL 环境，触发 SVG 降级。
    getBoundingClientRect: () => ({ width: 520, height: 96 }),
  };
  return node;
}

function harness({ reducedMotion = false } = {}) {
  const listeners = new Map();
  const document = {
    hidden: false,
    documentElement: { dataset: { theme: 'dark' } },
    hasFocus: () => true,
    createElement: tag => makeNode(tag),
    createElementNS: (_ns, tag) => makeNode(tag),
    addEventListener(type, fn) { listeners.set(type, fn); },
    removeEventListener(type) { listeners.delete(type); },
  };
  const window = {
    addEventListener() {},
    removeEventListener() {},
  };
  const scope = {
    console,
    Float32Array,
    document,
    window,
    getComputedStyle: () => ({ borderRadius: '20px' }),
    matchMedia: query => ({ matches: reducedMotion && query.includes('prefers-reduced-motion') }),
  };
  vm.createContext(scope);
  vm.runInContext(fs.readFileSync('web/composer-beam.js', 'utf8'), scope);
  return { scope, shell: makeNode('div') };
}

test('composer beam falls back cleanly to SVG when WebGL is unavailable and tracks active state', () => {
  const { scope, shell } = harness({ reducedMotion: false });
  const beam = scope.installComposerBeam(shell);
  assert.equal(beam.isActive(), false);

  beam.setActive(true);
  assert.equal(beam.isActive(), true);
  assert.equal(beam.mode(), 'svg');
  assert.equal(shell.dataset.beamActive, 'true');
  const svg = shell.children.find(child => child.tag === 'svg');
  assert.ok(svg, 'SVG fallback element should be attached');
  assert.equal(svg.dataset.active, 'true');
  assert.match(svg.getAttribute('viewBox'), /^0 0 526\.0 102\.0$/);

  beam.setActive(false);
  assert.equal(shell.dataset.beamActive, 'false');
  assert.equal(svg.dataset.active, 'false');

  beam.destroy();
  assert.equal(shell.children.length, 0);
  assert.equal(shell.dataset.beamActive, undefined);
});

test('composer beam respects prefers-reduced-motion with static active attribute only', () => {
  const { scope, shell } = harness({ reducedMotion: true });
  const beam = scope.installComposerBeam(shell);
  beam.setActive(true);
  assert.equal(beam.mode(), 'reduced');
  assert.equal(shell.dataset.beamActive, 'true');
  assert.equal(shell.children.length, 0);
  beam.destroy();
});
