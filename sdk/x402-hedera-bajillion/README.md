# @x402/hedera-bajillion

Zero-dependency Node.js 22+ ESM client for the gateway's x402 v2
`batch-settlement` / `hedera:testnet` / `bajillion-v1` binding.

```js
import { createBajillionClient, fetchAndVerifyDaBundle } from '@x402/hedera-bajillion';

const gatewayUrl = 'http://127.0.0.1:3000';
const client = createBajillionClient({
  gatewayUrl,
  agentId: 'my-registered-agent',
  async signPayment({ agentId, accepted }) {
    // Supply your own Commonware signer and payer-state manager.
    return { requestB64: await signCommonwareRequest(agentId, accepted) };
  },
});
const { response, body, receipt } = await client.fetchWithPayment('/crawl/city-desk/today');
console.log(response.status, new TextDecoder().decode(body), receipt?.commitmentId);
const bundle = await fetchAndVerifyDaBundle(gatewayUrl, 1);
console.log(bundle.da_hash);
```

`signPayment` must return the base64-encoded signed Commonware request bound
to the supplied requirement. Keep payer state in sync with acknowledged
receipts. The SDK generates an idempotency key unless you supply one, does not
follow redirects, and does not automatically sign or retry failed paid requests.
`body` contains bytes; `response` remains readable. A paid proxy response can
include a receipt even when the upstream returns an error.

`parsePaymentRequired` and `parsePaymentResponse` decode the gateway's
base64-JSON headers. Parsing does not verify Commonware receipt signatures.
`fetchAndVerifyDaBundle` checks the canonical body hash and the requested
epoch or hash. It preserves integers outside the JS safe range as `bigint`.
Verification does not establish that the hash was anchored on HCS; compare
it with the independently trusted HCS record when needed.

Run `npm test` in this directory.
