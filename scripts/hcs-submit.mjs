import {
  AccountId, Client, PrivateKey, TopicCreateTransaction, TopicMessageSubmitTransaction, TransactionId,
} from '@hashgraph/sdk';
import { existsSync, realpathSync } from 'node:fs';
import { setTimeout as pause } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';

const mirror = 'https://testnet.mirrornode.hedera.com/api/v1';

class PayerMismatch extends Error {
  constructor() {
    super('HCS transaction is unverified and belongs to a different payer; restore the original payer to retry');
  }
}

async function readMirror(path) {
  const response = await fetch(mirror + path, { signal: AbortSignal.timeout(5000) });
  if (response.status === 404) return null;
  if (!response.ok) throw new Error('Mirror Node request failed');
  return response.json();
}

async function evidence(topic, id, message) {
  const [account, start] = id.split('@');
  const found = await readMirror('/transactions/' + account + '-' + start.replace('.', '-'));
  const transaction = found?.transactions.find(tx =>
    tx.result === 'SUCCESS' && tx.name === 'CONSENSUSSUBMITMESSAGE');
  if (!transaction) return null;
  const entry = await readMirror('/topics/messages/' + transaction.consensus_timestamp);
  if (!entry) return null;
  if (entry.topic_id !== topic || Buffer.from(entry.message, 'base64').toString('utf8') !== message) {
    throw new Error('Mirror Node HCS message differs from the submitted topic or payload');
  }
  return {
    topic_id: topic,
    sequence_number: entry.sequence_number,
    consensus_timestamp: entry.consensus_timestamp,
    running_hash: entry.running_hash,
    transaction_id: id,
    message_json: message,
  };
}

function operatorClient(operator, key) {
  return Client.forTestnet().setOperator(operator, key).setRequestTimeout(12000);
}

export async function submit(topic, id, message, operator) {
  const parsed = /^(\d+\.\d+\.\d+)@(\d+)\.(\d{9})$/.exec(id);
  if (!parsed || parsed[0] !== id) throw new Error('Invalid journaled HCS transaction ID');
  const txId = TransactionId.fromString(id);
  const prior = await evidence(topic, id, message);
  if (prior) return prior;
  if (txId.accountId.toString() !== AccountId.fromString(operator).toString()) {
    throw new PayerMismatch();
  }
  const [, , seconds, nanos] = parsed;
  if (Date.now() / 1000 - (Number(seconds) + Number(nanos) / 1e9) < 120) {
    const key = PrivateKey.fromStringECDSA(process.env.BAJILLION_HCS_KEY);
    const client = operatorClient(operator, key);
    try {
      await new TopicMessageSubmitTransaction()
        .setTopicId(topic)
        .setMessage(message)
        .setMaxChunks(1)
        .setTransactionId(txId)
        .setRegenerateTransactionId(false)
        .execute(client);
    } catch {
      // A transport error or duplicate precheck does not rule out consensus.
    } finally {
      client.close();
    }
  }
  for (let i = 0; i < 15; i++) {
    const result = await evidence(topic, id, message);
    if (result) return result;
    await pause(1000);
  }
  throw new Error('HCS transaction not verified by Mirror Node');
}

async function main() {
  const [operation, topic, id, message] = process.argv.slice(2);
  const operator = process.env.BAJILLION_HCS_OPERATOR_ID;
  if (operation === 'create') {
    const key = PrivateKey.fromStringECDSA(process.env.BAJILLION_HCS_KEY);
    const client = operatorClient(operator, key);
    try {
      const response = await new TopicCreateTransaction()
        .setTopicMemo('Bajillion gateway close audit v1')
        .setSubmitKey(key.publicKey)
        .execute(client);
      const receipt = await response.getReceipt(client);
      return { topic_id: receipt.topicId.toString(), transaction_id: response.transactionId.toString() };
    } finally {
      client.close();
    }
  }
  if (operation !== 'submit' || !/^\d+\.\d+\.\d+$/.test(topic)
    || typeof message !== 'string' || Buffer.byteLength(message) > 1024) {
    throw new Error('Invalid HCS helper arguments');
  }
  return await submit(topic, id, message, operator);
}

if (process.argv[1] && existsSync(process.argv[1])
  && realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))) {
  try {
    console.log(JSON.stringify(await main()));
  } catch (error) {
    const mismatch = error instanceof PayerMismatch;
    console.error(mismatch ? error.message : 'HCS helper failed; no verified result');
    process.exitCode = mismatch ? 2 : 1;
  }
}
