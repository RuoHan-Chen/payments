import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { runInNewContext } from 'node:vm';

const html = readFileSync(new URL('../crates/payments-gateway/static/index.html', import.meta.url), 'utf8');
const landing = readFileSync(new URL('../crates/payments-gateway/static/landing.html', import.meta.url), 'utf8');
test('public crawl selects an agent that can afford the selected publisher', () => {
  const select = runInNewContext(landing.match(/^function fundedAgent[\s\S]*?^\}/m)[0] + '\nfundedAgent');
  const publishers = [{id: 'city-desk', priceTinybars: '20'}];
  const agents = [
    {id: 'small-budget', remainingTinybars: '19', payerEscrow: {balance: 100, forcedAt: 0}},
    {id: 'no-escrow', remainingTinybars: '100'},
    {id: 'underfunded', remainingTinybars: '100', payerEscrow: {balance: 19, forcedAt: 0}},
    {id: 'exiting', remainingTinybars: '100', payerEscrow: {balance: 100, forcedAt: 1}},
    {id: 'funded', remainingTinybars: '20', payerEscrow: {balance: 20, forcedAt: 0}},
  ];
  assert.equal(select({publishers, agents, settlement_mode:'evm'}, 'city-desk').id, 'funded');
  assert.equal(select({publishers, agents, settlement_mode:'mock'}, 'city-desk').id, 'no-escrow');
});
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

test('tab hashes select known views without accepting inherited names', () => {
  const tabForHash = runInNewContext(html.match(/^const tabs=\{[\s\S]*?^function tabForHash[^\n]+/m)[0] + '\ntabForHash');
  const tabs = [...html.matchAll(/data-tab="([^"]+)"/g)].map(match => match[1]);
  assert.deepEqual(tabs, ['console', 'receipts', 'publishers', 'settlement']);
  for (const tab of tabs) assert.equal(tabForHash('#' + tab), tab);
  for (const hash of ['', '#missing', '#constructor', '#__proto__', '#analytics']) {
    assert.equal(tabForHash(hash), 'console');
  }
});

test('filtering receipts retains a visible selection, selects a match, or clears the tracer', () => {
  const receiptSelection = runInNewContext(
    html.match(/^const receiptId[\s\S]*?^\}/m)[0] + '\nreceiptSelection',
  );
  const first = { agentId: 'agent-1', publisherId: 'city-desk', path: '/crawl/news', paymentResponse: { commitmentId: 'alpha' } };
  const second = { agentId: 'agent-2', publisherId: 'field-notes', path: '/crawl/field', paymentResponse: { commitmentId: 'beta' } };
  assert.equal(receiptSelection([first, second], '/crawl/', 'beta').selected, second);
  assert.equal(receiptSelection([first, second], ' CITY-DESK ', 'beta').selected, first);
  const empty = receiptSelection([first, second], 'unmatched', 'beta');
  assert.equal(empty.rows.length, 0);
  assert.equal(empty.selected, undefined);
});

test('publisher ledger counts open crawls and aggregates exact settled balances by payout address', () => {
  const publisherBalances = runInNewContext(
    html.match(/^function publisherBalances[\s\S]*?^\}/m)[0] + '\npublisherBalances',
  );
  const { crawls, balances } = publisherBalances({
    matrix: [{ publisherId: 'city-desk', count: 3 }, { publisherId: 'city-desk', count: 2 }],
    history: [
      { epoch: 3, payouts: [{ publisher: 'address', amountTinybars: '8', status: 'UNCLAIMED' }] },
      { epoch: 1, payouts: [{ publisher: 'address', amountTinybars: '9007199254740993', status: 'PAID', txHash: 'tx1' }] },
      { epoch: 2, payouts: [{ publisher: 'address', amountTinybars: '5', status: 'UNCLAIMED' }] },
    ],
  });
  assert.equal(crawls.get('city-desk'), 5);
  assert.equal(balances.get('address').paid, 9007199254740993n);
  assert.equal(balances.get('address').unclaimed, 13n);
  assert.equal(balances.get('address').nextEpoch, 2);
  assert.equal(balances.get('address').lastPaid.txHash, 'tx1');
});
