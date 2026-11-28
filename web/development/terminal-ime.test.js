import { test } from 'bun:test';
import { readFileSync } from 'node:fs';
import { strict as assert } from 'node:assert';

const source = readFileSync(new URL('./terminal.js', import.meta.url), 'utf8');
const start = source.indexOf('// ime-composition-step:start');
const end = source.indexOf('// ime-composition-step:end');
const body = source.slice(start, end);
const imeCompositionStep = new Function(`${body}\nreturn imeCompositionStep;`)();

test('an unchanged input-method composition is measured only once more', () => {
  const first = imeCompositionStep({ previous: '', followUp: false }, '2:4:800:1600:ni');
  assert.equal(first.skip, false);
  assert.deepEqual(first.state, { previous: '2:4:800:1600:ni', followUp: true });
  const follow = imeCompositionStep(first.state, '2:4:800:1600:ni');
  assert.equal(follow.skip, false);
  assert.equal(follow.state.followUp, false);
  const again = imeCompositionStep(follow.state, '2:4:800:1600:ni');
  assert.equal(again.skip, true);
  assert.equal(again.state, follow.state);
  const typed = imeCompositionStep(again.state, '2:4:800:1600:nihao');
  assert.equal(typed.skip, false);
  assert.equal(typed.state.followUp, true);
});
