'use strict';

const evidencePatterns = {
  contract: /^0x[0-9a-f]{40}$/i,
  account: /^0x[0-9a-f]{40}$/i,
  transaction: /^(?:0x[0-9a-f]{64}|\d+\.\d+\.\d+@\d+\.\d+)$/i,
  da: /^0x[0-9a-f]{64}$/i,
  topic: /^\d+\.\d+\.\d+$/,
};

function evidenceUrl(state, kind, value) {
  if (typeof value !== 'string' || !Object.hasOwn(evidencePatterns, kind) || !evidencePatterns[kind].test(value)) return null;
  if (kind === 'da') return '/api/da/by-hash/' + value;
  if (!state || state.settlement_mode === 'mock') return null;
  const base = state.hashscan_base_url || (state.chain_id === 296 ? 'https://hashscan.io/testnet' : null);
  if (!base) return null;
  try {
    const url = new URL(base);
    if (url.protocol !== 'https:' || url.username || url.password || url.search || url.hash) return null;
    const id = kind === 'transaction' && value.includes('@')
      ? value.replace(/@(\d+)\.(\d+)$/, '-$1-$2')
      : value;
    return url.href.replace(/\/+$/, '') + '/' + kind + '/' + id;
  } catch {
    return null;
  }
}

function evidenceNode(state, kind, value, {short = false, label} = {}) {
  const url = evidenceUrl(state, kind, value);
  const node = document.createElement(url ? 'a' : 'code');
  node.className = 'evidence-id';
  node.textContent = label ?? (short && value?.length > 18 ? value.slice(0, 10) + '…' + value.slice(-6) : value || 'Not configured');
  if (value) node.title = value;
  if (url) {
    node.href = url;
    node.target = '_blank';
    node.rel = 'noopener noreferrer';
  }
  return node;
}
