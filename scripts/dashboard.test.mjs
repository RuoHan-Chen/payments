import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { runInNewContext } from 'node:vm';

const html = readFileSync(new URL('../crates/payments-gateway/static/index.html', import.meta.url), 'utf8');
const canExecuteForced = runInNewContext(html.match(/^function canExecuteForced[^\n]+/m)[0] + '\ncanExecuteForced');

test('zero-balance forced requests can be cleared at the deadline or on halt', () => {
  const pending = { balance: 0, forcedAt: 100 };
  assert.equal(canExecuteForced({ forced_exit_cutoff: 99 }, pending), false);
  assert.equal(canExecuteForced({ forced_exit_cutoff: null }, pending), false);
  assert.equal(canExecuteForced({ forced_exit_cutoff: 100 }, pending), true);
  assert.equal(canExecuteForced({ escrow_halted: true }, pending), true);
  assert.equal(canExecuteForced({ escrow_halted: true }, { balance: 10, forcedAt: 0 }), true);
  assert.equal(canExecuteForced({ forced_exit_cutoff: 100 }, { balance: 0, forcedAt: 0 }), false);
});

test('idle Anvil enables forced exit and invalidates the render cache at the wall-clock deadline', () => {
  let now = 159_999;
  const { canExecuteForced, stateSnapshot } = runInNewContext(
    ['canExecuteForced', 'stateSnapshot'].map(name => html.match(new RegExp('^function '+name+'[^\\n]+', 'm'))[0]).join('\n')
      + '\n({canExecuteForced,stateSnapshot})',
    { Date: { now: () => now } },
  );
  const pending = { balance: 0, forcedAt: 100 };
  const state = { forced_exit_chain_now: 100, forced_exit_delay: 60, agents: [{ payerEscrow: pending }] };
  const before = stateSnapshot(state);
  assert.equal(canExecuteForced(state, pending), false);
  now = 160_000;
  assert.equal(canExecuteForced(state, pending), true);
  assert.notEqual(stateSnapshot(state), before);
  now = 159_999;
  assert.equal(canExecuteForced({ ...state, forced_exit_chain_now: 160 }, pending), true);
});
