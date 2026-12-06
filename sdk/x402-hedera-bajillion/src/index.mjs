import { createHash, randomUUID } from 'node:crypto';

const NETWORK = 'hedera:testnet';
const BINDING = 'bajillion-v1';
const HASH = /^0x[0-9a-f]{64}$/;
const integer = value => Number.isSafeInteger(value) && value >= 0;
const decimal = value => typeof value === 'string' && /^(0|[1-9][0-9]*)$/.test(value);
const string = value => typeof value === 'string' && value.length > 0;

function decode(header) {
  if (typeof header !== 'string' || header.length === 0 || header.length > 8192) {
    throw new TypeError('Missing or oversized x402 header');
  }
  const bytes = Buffer.from(header, 'base64');
  if (bytes.toString('base64') !== header) throw new TypeError('Invalid x402 base64');
  return JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(bytes));
}

function supported(option) {
  return option?.scheme === 'batch-settlement' && option.network === NETWORK &&
    option.extra?.binding === BINDING;
}

export function parsePaymentRequired(headerValue) {
  const challenge = decode(headerValue);
  const options = Array.isArray(challenge?.accepts) ? challenge.accepts.filter(supported) : [];
  if (challenge?.x402Version !== 2 || !string(challenge.resource?.url) ||
      !string(challenge.resource?.mimeType) || !options.length || options.some(option =>
        !string(option.asset) || !decimal(option.amount) || !string(option.payTo) ||
        !integer(option.maxTimeoutSeconds) || !string(option.extra.quoteId) ||
        !integer(option.extra.epoch) || !integer(option.extra.expiresAt) ||
        !string(option.extra.publisherId))) {
    throw new TypeError('Invalid Bajillion v2 payment requirements');
  }
  return challenge;
}

export function parsePaymentResponse(headerValue) {
  const receipt = decode(headerValue);
  if (receipt?.success !== true || receipt.network !== NETWORK ||
      receipt.extra?.binding !== BINDING || !integer(receipt.extra.epoch) ||
      !string(receipt.commitmentId) || typeof receipt.transaction !== 'string' ||
      !string(receipt.extra.receiptB64) || !string(receipt.extra.acknowledgementB64) ||
      !decimal(receipt.extra.cumulativeAmount)) {
    throw new TypeError('Invalid Bajillion payment response');
  }
  return receipt;
}

function gateway(gatewayUrl) {
  const url = new URL(gatewayUrl);
  if (!['http:', 'https:'].includes(url.protocol) || url.username || url.password) {
    throw new TypeError('Expected an HTTP(S) gateway URL');
  }
  return url;
}

export function createBajillionClient({ gatewayUrl, agentId, signPayment }) {
  const base = gateway(gatewayUrl);
  if (!string(agentId) || typeof signPayment !== 'function') {
    throw new TypeError('Expected an agent ID and payment signer');
  }
  return {
    async fetchWithPayment(path) {
      const url = new URL(path, base);
      if (url.origin !== base.origin || url.username || url.password || url.hash) {
        throw new TypeError('Expected a path on the configured gateway');
      }
      let response = await fetch(url, { redirect: 'manual' });
      let receipt = null;
      let paymentRequired = null;
      if (response.status === 402) {
        paymentRequired = parsePaymentRequired(response.headers.get('payment-required'));
        await response.body?.cancel();
        const resource = new URL(paymentRequired.resource.url);
        if (resource.pathname !== url.pathname || resource.search !== url.search) {
          throw new Error('Payment requirements do not match the requested resource');
        }
        const accepted = paymentRequired.accepts.find(supported);
        const { requestB64, idempotencyKey = randomUUID() } =
          await signPayment({ agentId, accepted, paymentRequired, url: url.href });
        if (!string(requestB64) || !string(idempotencyKey)) throw new TypeError('Invalid signer result');
        const authorization = {
          x402Version: 2, accepted,
          payload: { quoteId: accepted.extra.quoteId, idempotencyKey, agentId, requestB64 },
        };
        response = await fetch(url, {
          redirect: 'manual',
          headers: { 'payment-signature': Buffer.from(JSON.stringify(authorization)).toString('base64') },
        });
        const header = response.headers.get('payment-response');
        if (header === null) {
          await response.body?.cancel();
          throw new Error(`Paid request returned HTTP ${response.status} without a receipt`);
        }
        receipt = parsePaymentResponse(header);
        if (receipt.extra.epoch !== accepted.extra.epoch) throw new Error('Receipt epoch mismatch');
      }
      return { response, body: new Uint8Array(await response.clone().arrayBuffer()), receipt, paymentRequired };
    },
  };
}

function canonical(value) {
  if (typeof value === 'bigint') return value.toString();
  if (Array.isArray(value)) return `[${value.map(canonical).join(',')}]`;
  if (value !== null && typeof value === 'object') {
    const keys = Object.keys(value).sort((a, b) => Buffer.compare(Buffer.from(a), Buffer.from(b)));
    return `{${keys.map(key => `${JSON.stringify(key)}:${canonical(value[key])}`).join(',')}}`;
  }
  return JSON.stringify(value);
}

export async function fetchAndVerifyDaBundle(gatewayUrl, epochOrHash) {
  const byHash = typeof epochOrHash === 'string' && HASH.test(epochOrHash);
  if (!byHash && !(integer(epochOrHash) && epochOrHash > 0)) {
    throw new TypeError('Expected a positive safe-integer epoch or a 0x-prefixed DA hash');
  }
  const endpoint = byHash ? `/api/da/by-hash/${epochOrHash}` : `/api/da/${epochOrHash}`;
  const response = await fetch(new URL(endpoint, gateway(gatewayUrl)), { redirect: 'error' });
  if (!response.ok) throw new Error(`DA fetch returned HTTP ${response.status}`);
  const bundle = JSON.parse(await response.text(), (_, value, context) => {
    if (typeof value !== 'number') return value;
    if (!/^(0|[1-9][0-9]*)$/.test(context.source)) throw new TypeError('Invalid DA integer');
    return Number.isSafeInteger(value) ? value : BigInt(context.source);
  });
  if (!bundle?.body || !HASH.test(bundle.da_hash ?? '')) throw new TypeError('Invalid DA bundle');
  const actual = `0x${createHash('sha256').update(canonical(bundle.body)).digest('hex')}`;
  if (actual !== bundle.da_hash ||
      (byHash ? actual !== epochOrHash : bundle.body.manifest?.epoch !== epochOrHash)) {
    throw new Error('DA bundle hash or epoch mismatch');
  }
  return bundle;
}
