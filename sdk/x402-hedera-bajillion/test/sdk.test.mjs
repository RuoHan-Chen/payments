import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { createServer } from 'node:http';
import { test } from 'node:test';
import { createBajillionClient, fetchAndVerifyDaBundle, parsePaymentRequired, parsePaymentResponse } from '../src/index.mjs';

const encode = value => Buffer.from(JSON.stringify(value)).toString('base64');
const option = {
  scheme: 'batch-settlement', network: 'hedera:testnet', asset: '0.0.0',
  amount: '10', payTo: 'publisher', maxTimeoutSeconds: 60,
  extra: { quoteId: 'quote', binding: 'bajillion-v1', epoch: 1, expiresAt: 123, publisherId: 'city-desk' },
};
const receipt = {
  success: true, network: 'hedera:testnet', commitmentId: 'commitment', transaction: '',
  extra: { binding: 'bajillion-v1', epoch: 1, receiptB64: 'YQ==', acknowledgementB64: 'Yg==', cumulativeAmount: '10' },
};
const challenge = url => ({
  x402Version: 2, resource: { url, mimeType: 'text/plain' }, accepts: [option],
});

async function server(t, handler) {
  const http = createServer(handler).listen(0, '127.0.0.1');
  t.after(() => new Promise(resolve => http.close(resolve)));
  await once(http, 'listening');
  return `http://127.0.0.1:${http.address().port}`;
}

test('parses v2 headers and rejects malformed or incompatible headers', () => {
  const required = challenge('https://example.test/crawl/city-desk/today');
  assert.deepEqual(parsePaymentRequired(encode(required)), required);
  assert.deepEqual(parsePaymentResponse(encode(receipt)), receipt);
  assert.throws(() => parsePaymentRequired(encode({ ...required, x402Version: 1 })));
  assert.throws(() => parsePaymentRequired(encode({ ...required, accepts: [{ ...option, scheme: 'exact' }] })));
  assert.throws(() => parsePaymentResponse(encode({ ...receipt, network: 'other' })));
  assert.throws(() => parsePaymentResponse('not-base64'));
});

test('performs the HTTP 402 round trip and returns a receipt even for an upstream error', async t => {
  const path = '/crawl/city-desk/today?edition=1';
  let calls = 0;
  let authorization;
  const origin = await server(t, (request, response) => {
    calls++;
    if (!request.headers['payment-signature']) {
      return response.writeHead(402, { 'payment-required': encode(challenge(origin + request.url)) }).end();
    }
    authorization = JSON.parse(Buffer.from(request.headers['payment-signature'], 'base64'));
    response.writeHead(503, { 'payment-response': encode(receipt) }).end('upstream unavailable');
  });
  const client = createBajillionClient({
    gatewayUrl: origin, agentId: 'agent',
    signPayment: input => {
      assert.equal(input.url, origin + path);
      assert.deepEqual(input.accepted, option);
      return { requestB64: 'YQ==', idempotencyKey: 'request-1' };
    },
  });
  const result = await client.fetchWithPayment(path);
  assert.equal(calls, 2);
  assert.deepEqual(authorization, { x402Version: 2, accepted: option,
    payload: { quoteId: 'quote', agentId: 'agent', requestB64: 'YQ==', idempotencyKey: 'request-1' } });
  assert.equal(result.response.status, 503);
  assert.equal(new TextDecoder().decode(result.body), 'upstream unavailable');
  assert.deepEqual(result.receipt, receipt);
  await assert.rejects(client.fetchWithPayment('//elsewhere.example/path'), /configured gateway/);
});

test('verifies DA by epoch and hash, preserving integer precision and rejecting tampering', async t => {
  const canonical = '{"manifest":{"epoch":1,"total_payout":18446744073709551615},"registry":{"10":"a","2":"b"}}';
  const alternate = '{"registry":{"2":"b","10":"a"},"manifest":{"total_payout":18446744073709551615,"epoch":1}}';
  const hash = `0x${createHash('sha256').update(canonical).digest('hex')}`;
  let tampered = false;
  const origin = await server(t, (request, response) => {
    if (!['/api/da/1', '/api/da/by-hash/' + hash].includes(request.url)) return response.writeHead(404).end();
    const body = tampered ? alternate.replace('18446744073709551615', '18446744073709551614') : alternate;
    response.end(`{"da_hash":"${hash}","body":${body}}`);
  });
  const bundle = await fetchAndVerifyDaBundle(origin, 1);
  assert.equal(bundle.body.manifest.total_payout, 18446744073709551615n);
  assert.deepEqual(await fetchAndVerifyDaBundle(origin, hash), bundle);
  tampered = true;
  await assert.rejects(fetchAndVerifyDaBundle(origin, 1), /hash or epoch mismatch/);
});
