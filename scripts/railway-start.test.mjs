import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

test('Railway launcher rejects an unmounted data directory unless explicitly allowed', () => {
  const data = mkdtempSync(join(tmpdir(), 'bajillion-mount-test-'));
  try {
    const env = {
      PATH: process.env.PATH,
      BAJILLION_DATA_DIR: data,
      BAJILLION_CONTROL_TOKEN: 'fixture',
      BAJILLION_ESCROW: 'fixture',
      BAJILLION_VALIDATOR_ADDRESSES: 'fixture',
      BAJILLION_VALIDATOR_CONTEXT_JSON: 'fixture',
      BAJILLION_VALIDATOR_KEY_1: 'fixture',
      BAJILLION_VALIDATOR_KEY_2: 'fixture',
      BAJILLION_VALIDATOR_KEY_3: 'fixture',
    };
    const start = (override) => spawnSync('bash', [
      fileURLToPath(new URL('./railway-start.sh', import.meta.url)),
    ], { env: { ...env, ...override }, encoding: 'utf8' });
    const rejected = start();
    assert.equal(rejected.status, 1);
    assert.match(rejected.stderr, /Data directory must be a mounted volume/);
    const bypassed = start({ BAJILLION_ALLOW_EPHEMERAL_DATA: '1' });
    assert.notEqual(bypassed.status, 0);
    assert.match(bypassed.stderr, /generate a public Railway domain/);
  } finally {
    rmSync(data, { recursive: true });
  }
});
