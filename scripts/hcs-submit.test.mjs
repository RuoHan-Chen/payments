import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync, symlinkSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { PrivateKey } from '@hashgraph/sdk';
import { submit } from './hcs-submit.mjs';

const topic = '0.0.42';
const payer = '0.0.8';
const message = '{"epoch":2}';
const seconds = Math.floor(Date.now() / 1000);
const id = `0.0.7@${seconds}.456000000`;
const mirror = 'https://testnet.mirrornode.hedera.com/api/v1';
const transactionUrl = `${mirror}/transactions/0.0.7-${seconds}-456000000`;

test('recovers evidence from the old payer without loading a signing key', async t => {
  const loadKey = t.mock.method(PrivateKey, 'fromStringECDSA', () => {
    assert.fail('recovery must not load the signing key');
  });
  const timestamp = `${seconds}.555000000`;
  const fetch = t.mock.method(globalThis, 'fetch', async url => {
    if (url === transactionUrl) {
      return Response.json({ transactions: [
        { name: 'CONSENSUSSUBMITMESSAGE', result: 'SUCCESS', consensus_timestamp: timestamp },
      ] });
    }
    assert.equal(url, `${mirror}/topics/messages/${timestamp}`);
    return Response.json({
      topic_id: topic,
      sequence_number: 1,
      consensus_timestamp: timestamp,
      running_hash: 'mirror-running-hash',
      message: Buffer.from(message).toString('base64'),
    });
  });
  assert.deepEqual(await submit(topic, id, message, payer), {
    topic_id: topic,
    transaction_id: id,
    sequence_number: 1,
    consensus_timestamp: timestamp,
    running_hash: 'mirror-running-hash',
    message_json: message,
  });
  assert.equal(fetch.mock.callCount(), 2);
  assert.equal(loadKey.mock.callCount(), 0);
});

test('rejects an unconfirmed old payer only after querying Mirror Node', async t => {
  const fetch = t.mock.method(globalThis, 'fetch', async url => {
    assert.equal(url, transactionUrl);
    return new Response(null, { status: 404 });
  });
  await assert.rejects(submit(topic, id, message, payer), /belongs to a different payer/);
  assert.equal(fetch.mock.callCount(), 1);
});

test('does not query Mirror Node for a malformed journaled ID', async t => {
  const fetch = t.mock.method(globalThis, 'fetch', async () => new Response(null, { status: 404 }));
  await assert.rejects(submit(topic, id + '?scheduled', message, payer), /Invalid journaled HCS transaction ID/);
  assert.equal(fetch.mock.callCount(), 0);
});

test('import is inert but executing the helper through a symlink runs main', t => {
  const helper = new URL('./hcs-submit.mjs', import.meta.url);
  const imported = spawnSync(process.execPath, [
    '--input-type=module', '--eval', `await import(${JSON.stringify(helper.href)})`,
    fileURLToPath(import.meta.url),
  ], { encoding: 'utf8' });
  assert.ifError(imported.error);
  assert.equal(imported.status, 0, imported.stderr);
  assert.equal(imported.stdout, '');
  assert.equal(imported.stderr, '');

  const directory = mkdtempSync(join(tmpdir(), 'bajillion-hcs-'));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const link = join(directory, 'hcs-submit.mjs');
  symlinkSync(fileURLToPath(helper), link);
  const executed = spawnSync(process.execPath, [link, 'invalid-operation'], { encoding: 'utf8' });
  assert.ifError(executed.error);
  assert.equal(executed.status, 1);
  assert.match(executed.stderr, /HCS helper failed; no verified result/);
});
