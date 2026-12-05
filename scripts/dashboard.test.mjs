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
