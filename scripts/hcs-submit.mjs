import {
  Client, PrivateKey, TopicCreateTransaction, TopicMessageSubmitTransaction, TransactionId,
} from '@hashgraph/sdk';
import { setTimeout as pause } from 'node:timers/promises';

const mirror = 'https://testnet.mirrornode.hedera.com/api/v1';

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

async function submit(client, topic, id, message) {
  const prior = await evidence(topic, id, message);
  if (prior) return prior;
  const start = Number(id.split('@')[1]);
  if (Date.now() / 1000 - start < 120) {
    try {
      await new TopicMessageSubmitTransaction()
        .setTopicId(topic)
        .setMessage(message)
        .setMaxChunks(1)
        .setTransactionId(TransactionId.fromString(id))
        .setRegenerateTransactionId(false)
        .execute(client);
    } catch {
      // A transport error or duplicate precheck does not rule out consensus.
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
  const key = PrivateKey.fromStringECDSA(process.env.BAJILLION_HCS_KEY);
  const client = Client.forTestnet().setOperator(operator, key).setRequestTimeout(12000);
  try {
    if (operation === 'create') {
      const response = await new TopicCreateTransaction()
        .setTopicMemo('Bajillion gateway close audit v1')
        .setSubmitKey(key.publicKey)
        .execute(client);
      const receipt = await response.getReceipt(client);
      return { topic_id: receipt.topicId.toString(), transaction_id: response.transactionId.toString() };
    }
    if (operation !== 'submit' || !id.startsWith(operator + '@')
      || !/^\d+\.\d+\.\d+$/.test(topic) || Buffer.byteLength(message) > 1024) {
      throw new Error('Invalid HCS helper arguments');
    }
    return await submit(client, topic, id, message);
  } finally {
    client.close();
  }
}

try {
  console.log(JSON.stringify(await main()));
} catch {
  console.error('HCS helper failed; no verified result');
  process.exitCode = 1;
}
