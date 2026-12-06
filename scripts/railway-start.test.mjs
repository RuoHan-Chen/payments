import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { once } from 'node:events';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';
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

for (const scenario of ['gateway exit', 'quorum loss', 'termination']) {
  test(`Railway supervisor handles ${scenario} and reaps its children`, { timeout: 5000 }, async () => {
    const data = mkdtempSync(join(tmpdir(), 'bajillion-supervisor-test-'));
    const env = {
      PATH: `${data}:${process.env.PATH}`,
      BAJILLION_DATA_DIR: data,
      BAJILLION_ALLOW_EPHEMERAL_DATA: '1',
      BAJILLION_PUBLIC_ORIGIN: 'https://fixture.example',
      BAJILLION_CONTROL_TOKEN: 'fixture',
      BAJILLION_ESCROW: 'fixture',
      BAJILLION_VALIDATOR_ADDRESSES: 'fixture',
      BAJILLION_VALIDATOR_CONTEXT_JSON: 'fixture',
      BAJILLION_VALIDATOR_KEY_1: 'fixture',
      BAJILLION_VALIDATOR_KEY_2: 'fixture',
      BAJILLION_VALIDATOR_KEY_3: 'fixture',
    };
    const launcher = fileURLToPath(new URL('./railway-start.sh', import.meta.url));
    writeFileSync(join(data, 'curl'), '#!/usr/bin/env bash\nexit 0\n', { mode: 0o755 });
    writeFileSync(join(data, 'payments-validator'),
      `#!/usr/bin/env bash\npidfile="${data}/\${BAJILLION_VALIDATOR_BIND##*:}"\necho "$$" > "$pidfile.tmp"\nmv "$pidfile.tmp" "$pidfile"\nexec sleep 60\n`, { mode: 0o755 });
    writeFileSync(join(data, 'payments-gateway'),
      `#!/usr/bin/env bash\necho "$$" > "${data}/gateway.tmp"\nmv "${data}/gateway.tmp" "${data}/gateway"\nexec sleep 60\n`, { mode: 0o755 });
    const supervisor = spawn('bash', [launcher], { env, stdio: 'ignore' });
    const closed = once(supervisor, 'close');
    try {
      const markers = ['gateway', '3101', '3102', '3103'].map((name) => join(data, name));
      for (let attempt = 0; attempt < 100 && !markers.every(existsSync); attempt++) {
        await delay(20);
      }
      const pids = markers.map((name) => Number(readFileSync(name, 'utf8').trim()));
      if (scenario === 'gateway exit') {
        process.kill(pids[0]);
      } else if (scenario === 'quorum loss') {
        process.kill(pids[1]);
        await delay(500);
        assert.equal(supervisor.exitCode, null, 'one lost validator must not stop the gateway');
        process.kill(pids[2]);
      } else {
        supervisor.kill('SIGTERM');
      }
      assert.deepEqual(await closed, [scenario === 'termination' ? 143 : 1, null]);
      for (const pid of pids) {
        assert.throws(() => process.kill(pid, 0), { code: 'ESRCH' });
      }
    } finally {
      if (supervisor.exitCode === null) supervisor.kill('SIGTERM');
      rmSync(data, { recursive: true });
    }
  });
}
