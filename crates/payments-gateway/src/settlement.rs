pub use crate::audit::{AuditSink, NoopAuditSink};
use crate::{
    display_hex, merkle::keccak, parse_hex, Address, Error, Hash, Manifest, Payout, Result,
};
use async_trait::async_trait;
use rlp::RlpStream;
use secp256k1::{Message, Secp256k1, SecretKey};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkInfo {
    pub chain_id: u64,
    pub escrow: Address,
    pub rpc_value_multiplier: u64,
    pub asset: String,
    pub token: Option<Address>,
}

impl NetworkInfo {
    pub fn new(chain_id: u64, escrow: Address) -> Self {
        Self {
            chain_id,
            escrow,
            rpc_value_multiplier: if chain_id == 296 { 10_000_000_000 } else { 1 },
            asset: "0.0.0".into(),
            token: None,
        }
    }

    pub fn with_token(mut self, asset: String, token: Address) -> Result<Self> {
        let matches_id = || {
            let mut parts = asset.split('.');
            let shard: u32 = parts.next()?.parse().ok()?;
            let realm: u64 = parts.next()?.parse().ok()?;
            let number: u64 = parts.next()?.parse().ok()?;
            (number != 0 && parts.next().is_none()).then(|| {
                [
                    &shard.to_be_bytes()[..],
                    &realm.to_be_bytes(),
                    &number.to_be_bytes(),
                ]
                .concat()
                    == token
            })
        };
        if token == [0; 20]
            || !(parse_hex::<20>(&asset).ok() == Some(token) || matches_id() == Some(true))
        {
            return Err(Error::Invalid("asset does not match token address"));
        }
        self.asset = asset;
        self.token = Some(token);
        self.rpc_value_multiplier = 1;
        Ok(self)
    }

    pub fn rpc_value(&self, tinybars: u64) -> u128 {
        u128::from(tinybars) * u128::from(self.rpc_value_multiplier)
    }

    pub fn tinybars(&self, value: u128) -> Result<u64> {
        let factor = u128::from(self.rpc_value_multiplier);
        if factor == 0 || !value.is_multiple_of(factor) {
            return Err(Error::Invalid(
                "RPC amount is not an integral tinybar value",
            ));
        }
        (value / factor)
            .try_into()
            .map_err(|_| Error::Invalid("RPC balance exceeds u64 tinybars"))
    }

    pub fn tx_link(&self, hash: &str) -> Option<String> {
        (self.chain_id == 296 && !hash.is_empty())
            .then(|| format!("https://hashscan.io/testnet/transaction/{hash}"))
    }
}

#[derive(Clone, Debug)]
pub struct PublishedClose {
    pub claim_root: Hash,
    pub matrix_root: Hash,
    pub total_payout: u128,
    pub tx_hash: String,
}

pub(crate) type CloseHistory = BTreeMap<u64, (Manifest, String)>;
pub(crate) type Claims = BTreeMap<(u64, Address), String>;

#[derive(Clone, Copy, Default, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PayerEscrow {
    pub balance: u64,
    pub soft_amount: u64,
    pub forced_at: u64,
    pub claimable: u64,
}

#[async_trait]
pub trait SettlementAdapter: Send + Sync {
    async fn publish_close(&self, manifest: &Manifest, verifier_proof: &[u8]) -> Result<String>;
    async fn claim_payout(&self, epoch: u64, payout: &Payout) -> Result<String>;
    async fn claim_batch(&self, epoch: u64, payouts: &[Payout]) -> Result<String>;
    async fn query_epoch_root(&self, epoch: u64) -> Result<Option<PublishedClose>>;
    async fn query_claim(&self, epoch: u64, publisher: Address) -> Result<Option<String>>;
    async fn escrow_balance(&self) -> Result<u64>;
    async fn escrow_halted(&self) -> Result<bool> {
        Ok(false)
    }
    async fn payer_escrow(&self, _: Address) -> Result<Option<PayerEscrow>> {
        Ok(None)
    }
    async fn forced_withdraw_requested(&self, payer: Address) -> Result<bool> {
        Ok(self
            .payer_escrow(payer)
            .await?
            .is_some_and(|funding| funding.forced_at != 0))
    }
    fn network_info(&self) -> &NetworkInfo;
    fn restore_from_journal(&self, _: &CloseHistory, _: &Claims) -> Result<()> {
        Ok(())
    }
    fn is_mock(&self) -> bool {
        false
    }
}

#[derive(Default)]
struct MockChain {
    unallocated: u64,
    closes: CloseHistory,
    claims: Claims,
}

#[derive(Clone)]
pub struct MockSettlementAdapter {
    info: NetworkInfo,
    chain: Arc<Mutex<MockChain>>,
}

impl MockSettlementAdapter {
    pub fn new(info: NetworkInfo, unallocated: u64) -> Self {
        Self {
            info,
            chain: Arc::new(Mutex::new(MockChain {
                unallocated,
                ..MockChain::default()
            })),
        }
    }
}

#[async_trait]
impl SettlementAdapter for MockSettlementAdapter {
    fn restore_from_journal(&self, closes: &CloseHistory, claims: &Claims) -> Result<()> {
        let mut chain = self.chain.lock().unwrap();
        if chain.closes.is_empty() {
            chain.unallocated =
                closes
                    .values()
                    .try_fold(chain.unallocated, |balance, (manifest, _)| {
                        u64::try_from(manifest.total_payout)
                            .ok()
                            .and_then(|amount| balance.checked_sub(amount))
                            .ok_or(Error::Conflict("underfunded mock escrow in journal"))
                    })?;
            chain.closes.clone_from(closes);
            chain.claims.clone_from(claims);
        }
        Ok(())
    }

    fn is_mock(&self) -> bool {
        true
    }

    async fn publish_close(&self, manifest: &Manifest, _: &[u8]) -> Result<String> {
        let mut chain = self.chain.lock().unwrap();
        if manifest.epoch != chain.closes.len() as u64 + 1 || manifest.total_payout == 0 {
            return Err(Error::Conflict("invalid mock epoch or payout"));
        }
        chain.unallocated = u64::try_from(manifest.total_payout)
            .ok()
            .and_then(|amount| chain.unallocated.checked_sub(amount))
            .ok_or(Error::Conflict("underfunded escrow"))?;
        let hash = format!("mock-close-{}", manifest.epoch);
        chain
            .closes
            .insert(manifest.epoch, (manifest.clone(), hash.clone()));
        Ok(hash)
    }

    async fn claim_payout(&self, epoch: u64, payout: &Payout) -> Result<String> {
        self.claim_batch(epoch, std::slice::from_ref(payout)).await
    }

    async fn claim_batch(&self, epoch: u64, payouts: &[Payout]) -> Result<String> {
        let mut chain = self.chain.lock().unwrap();
        let (manifest, _) = chain.closes.get(&epoch).ok_or(Error::NotFound("epoch"))?;
        let mut seen = std::collections::BTreeSet::new();
        for payout in payouts {
            if !manifest.payouts.contains(payout)
                || !seen.insert(payout.publisher)
                || chain.claims.contains_key(&(epoch, payout.publisher))
            {
                return Err(Error::Conflict("invalid or duplicate claim"));
            }
        }
        let hash = format!("mock-claim-{epoch}-{}", chain.claims.len() + 1);
        for payout in payouts {
            chain.claims.insert((epoch, payout.publisher), hash.clone());
        }
        Ok(hash)
    }

    async fn query_epoch_root(&self, epoch: u64) -> Result<Option<PublishedClose>> {
        Ok(self
            .chain
            .lock()
            .unwrap()
            .closes
            .get(&epoch)
            .map(|(manifest, tx_hash)| PublishedClose {
                claim_root: manifest.claim_root,
                matrix_root: manifest.matrix_root,
                total_payout: manifest.total_payout,
                tx_hash: tx_hash.clone(),
            }))
    }

    async fn query_claim(&self, epoch: u64, publisher: Address) -> Result<Option<String>> {
        Ok(self
            .chain
            .lock()
            .unwrap()
            .claims
            .get(&(epoch, publisher))
            .cloned())
    }

    async fn escrow_balance(&self) -> Result<u64> {
        Ok(self.chain.lock().unwrap().unallocated)
    }
    fn network_info(&self) -> &NetworkInfo {
        &self.info
    }
}

pub struct EvmMerkleSettlement {
    info: NetworkInfo,
    rpc_url: String,
    client: reqwest::Client,
    secret: SecretKey,
    sender: Address,
    send_lock: tokio::sync::Mutex<()>,
}

impl EvmMerkleSettlement {
    pub async fn connect(
        rpc_url: String,
        info: NetworkInfo,
        private_key: [u8; 32],
    ) -> Result<Self> {
        let secret = SecretKey::from_slice(&private_key)
            .map_err(|_| Error::Invalid("invalid EVM signing key"))?;
        let public = secp256k1::PublicKey::from_secret_key(&Secp256k1::new(), &secret)
            .serialize_uncompressed();
        let sender = keccak(&public[1..])[12..].try_into().unwrap();
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|_| Error::Settlement("could not initialize RPC client".into()))?;
        let adapter = Self {
            info,
            rpc_url,
            client,
            secret,
            sender,
            send_lock: tokio::sync::Mutex::new(()),
        };
        if adapter.quantity("eth_chainId", json!([])).await? != u128::from(adapter.info.chain_id) {
            return Err(Error::Conflict(
                "RPC chain ID does not match settlement configuration",
            ));
        }
        if adapter
            .rpc(
                "eth_getCode",
                json!([display_hex(&adapter.info.escrow), "latest"]),
            )
            .await?
            .as_str()
            == Some("0x")
        {
            return Err(Error::Invalid("escrow has no deployed bytecode"));
        }
        let configured = adapter.rpc_with_legacy_fallback(
            "eth_call",
            json!([{"to":display_hex(&adapter.info.escrow),"data":display_hex(&calldata("token()", &[]))}, "latest"]),
            adapter.info.token.is_none(),
        ).await?;
        if let Some(token) = adapter.info.token {
            if parse_hex::<32>(configured.as_str().unwrap_or_default())? != address_word(token) {
                return Err(Error::Conflict("escrow token does not match configuration"));
            }
        } else if configured != "0x" {
            return Err(Error::Conflict("token escrow requires asset configuration"));
        }
        Ok(adapter)
    }

    pub async fn deposit(&self, amount: u64) -> Result<String> {
        if amount == 0 {
            return Err(Error::Invalid("zero deposit"));
        }
        if self.info.token.is_some() {
            self.send(calldata("deposit(uint256)", &[word(amount)]), 0)
                .await
        } else {
            self.send(calldata("deposit()", &[]), self.info.rpc_value(amount))
                .await
        }
    }

    pub async fn deposit_for(&self, payer: Address, amount: u64) -> Result<String> {
        let payer = address_word(payer);
        if self.info.token.is_some() {
            self.send(
                calldata("depositFor(address,uint256)", &[payer, word(amount)]),
                0,
            )
            .await
        } else {
            self.send(
                calldata("depositFor(address)", &[payer]),
                self.info.rpc_value(amount),
            )
            .await
        }
    }

    pub fn sender(&self) -> Address {
        self.sender
    }

    pub async fn request_soft_withdraw(&self, amount: u64) -> Result<String> {
        self.send(calldata("requestSoftWithdraw(uint256)", &[word(amount)]), 0)
            .await
    }

    pub async fn claim_withdrawal(&self) -> Result<String> {
        self.send(calldata("claimWithdrawal()", &[]), 0).await
    }

    pub async fn request_forced_withdraw(&self) -> Result<String> {
        self.send(calldata("requestForcedWithdraw()", &[]), 0).await
    }

    pub(crate) async fn forced_exit_timing(&self) -> Result<(u64, u64)> {
        let (block, delay) = tokio::try_join!(
            self.rpc("eth_getBlockByNumber", json!(["latest", false])),
            self.call(calldata("forcedWithdrawDelay()", &[])),
        )?;
        let timestamp = u64::try_from(quantity(&block["timestamp"])?)
            .map_err(|_| Error::Invalid("invalid block timestamp"))?;
        let delay = u64::try_from(quantity(&delay)?)
            .map_err(|_| Error::Invalid("invalid forced withdrawal delay"))?;
        Ok((timestamp, delay))
    }

    pub async fn execute_forced_withdraw(&self) -> Result<String> {
        self.send(calldata("executeForcedWithdraw()", &[]), 0).await
    }

    pub async fn account_balance(&self, account: Address) -> Result<u64> {
        if let Some(token) = self.info.token {
            let data = calldata("balanceOf(address)", &[address_word(account)]);
            return saturated_balance(
                &self
                    .rpc(
                        "eth_call",
                        json!([{"to": display_hex(&token), "data":display_hex(&data)}, "latest"]),
                    )
                    .await?,
            );
        }
        self.info.tinybars(
            self.quantity("eth_getBalance", json!([display_hex(&account), "latest"]))
                .await?,
        )
    }

    async fn rpc(&self, method: &str, params: Value) -> Result<Value> {
        self.rpc_with_legacy_fallback(method, params, false).await
    }

    async fn rpc_with_legacy_fallback(
        &self,
        method: &str,
        params: Value,
        allow_empty_revert: bool,
    ) -> Result<Value> {
        let response = self
            .client
            .post(&self.rpc_url)
            .json(&json!({
                "jsonrpc": "2.0", "id": 1, "method": method, "params": params,
            }))
            .send()
            .await
            .map_err(|_| Error::Settlement(format!("{method}: RPC transport error")))?
            .error_for_status()
            .map_err(|_| Error::Settlement(format!("{method}: RPC HTTP error")))?;
        let body: Value = response
            .json()
            .await
            .map_err(|_| Error::Settlement(format!("{method}: invalid RPC response")))?;
        if let Some(error) = body.get("error") {
            let code = error
                .get("code")
                .and_then(Value::as_i64)
                .unwrap_or_default();
            let detail = error.get("message").and_then(Value::as_str).unwrap_or("");
            let reverted = detail.to_ascii_lowercase().contains("revert");
            if allow_empty_revert && reverted && error.get("data").is_none_or(|data| data == "0x") {
                return Ok(json!("0x"));
            }
            let reason = if reverted {
                "execution reverted"
            } else {
                "RPC rejected call"
            };
            return Err(Error::Settlement(format!("{method}: {reason} ({code})")));
        }
        body.get("result")
            .cloned()
            .ok_or_else(|| Error::Settlement(format!("{method}: missing RPC result")))
    }

    async fn quantity(&self, name: &str, params: Value) -> Result<u128> {
        quantity(&self.rpc(name, params).await?)
    }

    async fn call(&self, data: Vec<u8>) -> Result<Value> {
        self.rpc(
            "eth_call",
            json!([{"to":display_hex(&self.info.escrow),"data": display_hex(&data)}, "latest"]),
        )
        .await
    }

    async fn forced_exit_shortfall(&self, debits: &[(Address, u64)]) -> Result<u128> {
        let mut shortfall = 0u128;
        for &(payer, debit) in debits {
            let args = [address_word(payer)];
            let balance = quantity(&self.call(calldata("payerEscrow(address)", &args)).await?)?;
            if let Some(missing) = u128::from(debit).checked_sub(balance).filter(|&n| n > 0) {
                let result = self
                    .rpc_with_legacy_fallback(
                        "eth_call",
                        json!([{"to":display_hex(&self.info.escrow),"data":display_hex(&calldata("forcedExitCompleted(address)", &args))}, "latest"]),
                        true,
                    )
                    .await?;
                if result == "0x" || hash(&result)? != word(1) {
                    return Err(Error::Settlement("close debit exceeds payer escrow".into()));
                }
                shortfall += missing;
            }
        }
        Ok(shortfall)
    }

    async fn send(&self, data: Vec<u8>, value: u128) -> Result<String> {
        self.send_to(self.info.escrow, data, value).await
    }

    async fn send_to(&self, recipient: Address, data: Vec<u8>, value: u128) -> Result<String> {
        let _guard = self.send_lock.lock().await;
        let from = display_hex(&self.sender);
        let to = display_hex(&recipient);
        let nonce = self
            .quantity("eth_getTransactionCount", json!([from, "pending"]))
            .await?;
        let price = self.quantity("eth_gasPrice", json!([])).await?;
        let estimate = self.quantity("eth_estimateGas", json!([{"from":from,"to":to,"data":display_hex(&data),"value":format!("0x{value:x}")}])).await?;
        let gas = estimate
            .checked_add(estimate / 5)
            .ok_or(Error::Invalid("gas overflow"))?;
        let raw = self.sign(recipient, nonce, price, gas, value, &data);
        let hash = display_hex(&keccak(&raw));
        let result = self
            .rpc("eth_sendRawTransaction", json!([display_hex(&raw)]))
            .await?;
        if result.as_str() != Some(&hash) {
            return Err(Error::Settlement(
                "RPC returned an unexpected transaction hash".into(),
            ));
        }
        for _ in 0..40 {
            let receipt = self.rpc("eth_getTransactionReceipt", json!([hash])).await?;
            if !receipt.is_null() {
                return if quantity(&receipt["status"])? == 1 {
                    Ok(hash)
                } else {
                    Err(Error::Settlement(format!("transaction reverted: {hash}")))
                };
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        Err(Error::Settlement(format!(
            "transaction receipt pending: {hash}"
        )))
    }

    fn sign(
        &self,
        recipient: Address,
        nonce: u128,
        price: u128,
        gas: u128,
        value: u128,
        data: &[u8],
    ) -> Vec<u8> {
        let fields = |s: &mut RlpStream| {
            s.append(&nonce)
                .append(&price)
                .append(&gas)
                .append(&recipient.as_slice())
                .append(&value)
                .append(&data);
        };
        let chain = u128::from(self.info.chain_id);
        let mut unsigned = RlpStream::new_list(9);
        fields(&mut unsigned);
        unsigned
            .append(&chain)
            .append_empty_data()
            .append_empty_data();
        let sig = Secp256k1::new()
            .sign_ecdsa_recoverable(&Message::from_digest(keccak(&unsigned.out())), &self.secret);
        let (recovery, signature) = sig.serialize_compact();
        let mut signed = RlpStream::new_list(9);
        fields(&mut signed);
        signed.append(&(chain * 2 + 35 + recovery.to_i32() as u128));
        for component in signature.chunks_exact(32) {
            let trimmed = &component[component.iter().position(|&b| b != 0).unwrap_or(32)..];
            signed.append(&trimmed);
        }
        signed.out().to_vec()
    }

    async fn event(&self, topics: Vec<String>) -> Result<Value> {
        // Query the unique indexed event for this epoch/publisher.
        let result = self.rpc("eth_getLogs", json!([{
            "address": display_hex(&self.info.escrow), "fromBlock":"0x0", "toBlock":"latest", "topics": topics,
        }])).await?;
        let logs = result
            .as_array()
            .ok_or_else(|| Error::Settlement("invalid event response".into()))?;
        match logs.as_slice() {
            [log] => Ok(log.clone()),
            [] => Err(Error::Settlement(
                "transaction event not indexed yet".into(),
            )),
            _ => Err(Error::Conflict("multiple matching escrow events")),
        }
    }
}

#[async_trait]
impl SettlementAdapter for EvmMerkleSettlement {
    async fn forced_withdraw_requested(&self, payer: Address) -> Result<bool> {
        let data = self
            .call(calldata(
                "forcedWithdrawRequestedAt(address)",
                &[address_word(payer)],
            ))
            .await?;
        Ok(quantity(&data)? != 0)
    }

    async fn publish_close(&self, manifest: &Manifest, verifier_proof: &[u8]) -> Result<String> {
        let (debits_addresses, debits_values) = delta_arrays(&manifest.payer_debits);
        let (withdraw_addresses, withdraw_values) = delta_arrays(&manifest.withdrawals);
        let deltas = encode_dynamic_tuple(&[
            debits_addresses,
            debits_values,
            withdraw_addresses,
            withdraw_values,
        ]);
        let mut data = calldata(
            "closeEpoch(uint64,bytes32,bytes32,uint256,(address[],uint256[],address[],uint256[]),bytes)",
            &[
                word(manifest.epoch),
                manifest.claim_root,
                manifest.matrix_root,
                wide(manifest.total_payout),
                word(192),
                word(192 + deltas.len() as u64),
            ],
        );
        data.extend(deltas);
        data.extend(word(verifier_proof.len() as u64));
        data.extend(verifier_proof);
        data.resize(data.len() + (32 - verifier_proof.len() % 32) % 32, 0);
        let shortfall = self.forced_exit_shortfall(&manifest.payer_debits).await?;
        if let Some(token) = self.info.token {
            if shortfall != 0 {
                let data = calldata(
                    "allowance(address,address)",
                    &[address_word(self.sender), address_word(self.info.escrow)],
                );
                let allowance = hash(
                    &self
                        .rpc(
                            "eth_call",
                            json!([{"to":display_hex(&token),"data":display_hex(&data)}, "latest"]),
                        )
                        .await?,
                )?;
                if allowance < wide(shortfall) {
                    self.send_to(
                        token,
                        calldata(
                            "approve(address,uint256)",
                            &[address_word(self.info.escrow), wide(shortfall)],
                        ),
                        0,
                    )
                    .await?;
                }
            }
            return self.send(data, 0).await;
        }
        let value = shortfall
            .checked_mul(u128::from(self.info.rpc_value_multiplier))
            .ok_or(Error::Invalid(
                "forced-exit shortfall exceeds RPC value range",
            ))?;
        self.send(data, value).await
    }

    async fn claim_payout(&self, epoch: u64, p: &Payout) -> Result<String> {
        let mut words = vec![
            word(epoch),
            address_word(p.publisher),
            word(p.amount_tinybars),
            word(128),
            word(p.proof.len() as u64),
        ];
        words.extend(&p.proof);
        self.send(
            calldata("claim(uint64,address,uint256,bytes32[])", &words),
            0,
        )
        .await
    }

    async fn claim_batch(&self, epoch: u64, payouts: &[Payout]) -> Result<String> {
        let len = payouts.len() as u64;
        let mut words = vec![
            word(epoch),
            word(128),
            word(128 + 32 * (1 + len)),
            word(128 + 64 * (1 + len)),
            word(len),
        ];
        words.extend(payouts.iter().map(|p| address_word(p.publisher)));
        words.push(word(len));
        words.extend(payouts.iter().map(|p| word(p.amount_tinybars)));
        words.push(word(len));
        let mut offset = 32 * len;
        for payout in payouts {
            words.push(word(offset));
            offset += 32 * (1 + payout.proof.len() as u64);
        }
        for payout in payouts {
            words.push(word(payout.proof.len() as u64));
            words.extend(&payout.proof);
        }
        self.send(
            calldata("claimBatch(uint64,address[],uint256[],bytes32[][])", &words),
            0,
        )
        .await
    }

    async fn query_epoch_root(&self, epoch: u64) -> Result<Option<PublishedClose>> {
        let claim_root = hash(
            &self
                .call(calldata("epochClaimRoots(uint64)", &[word(epoch)]))
                .await?,
        )?;
        if claim_root == [0; 32] {
            return Ok(None);
        }
        let event = self
            .event(vec![
                display_hex(&keccak(b"EpochClosed(uint64,bytes32,bytes32,uint256)")),
                display_hex(&word(epoch)),
            ])
            .await?;
        let fields: [u8; 96] = parse_hex(event["data"].as_str().unwrap_or_default())?;
        if fields[..32] != claim_root || fields[64..80] != [0; 16] {
            return Err(Error::Conflict("escrow event and root do not match"));
        }
        Ok(Some(PublishedClose {
            claim_root,
            matrix_root: fields[32..64].try_into().unwrap(),
            total_payout: u128::from_be_bytes(fields[80..].try_into().unwrap()),
            tx_hash: transaction_hash(&event)?,
        }))
    }

    async fn query_claim(&self, epoch: u64, publisher: Address) -> Result<Option<String>> {
        let data = self
            .call(calldata(
                "claimed(uint64,address)",
                &[word(epoch), address_word(publisher)],
            ))
            .await?;
        if quantity(&data)? == 0 {
            return Ok(None);
        }
        let event = self
            .event(vec![
                display_hex(&keccak(b"PayoutClaimed(uint64,address,uint256)")),
                display_hex(&word(epoch)),
                display_hex(&address_word(publisher)),
            ])
            .await?;
        Ok(Some(transaction_hash(&event)?))
    }

    async fn escrow_balance(&self) -> Result<u64> {
        saturated_balance(&self.call(calldata("unallocatedEscrow()", &[])).await?)
    }

    async fn escrow_halted(&self) -> Result<bool> {
        let result = self.rpc_with_legacy_fallback(
            "eth_call",
            json!([{"to":display_hex(&self.info.escrow),"data":display_hex(&calldata("halted()", &[]))}, "latest"]),
            true,
        ).await?;
        if result == "0x" {
            return Ok(false);
        }
        match hash(&result)? {
            value if value == word(0) => Ok(false),
            value if value == word(1) => Ok(true),
            _ => Err(Error::Settlement("invalid halted() response".into())),
        }
    }

    async fn payer_escrow(&self, payer: Address) -> Result<Option<PayerEscrow>> {
        let args = [address_word(payer)];
        let (balance, soft, forced, claimable) = tokio::try_join!(
            self.call(calldata("payerEscrow(address)", &args)),
            self.call(calldata("softWithdrawals(address)", &args)),
            self.call(calldata("forcedWithdrawRequestedAt(address)", &args)),
            self.call(calldata("claimableWithdrawals(address)", &args)),
        )?;
        let soft = parse_hex::<96>(soft.as_str().unwrap_or_default())?;
        Ok(Some(PayerEscrow {
            balance: saturated_balance(&balance)?,
            soft_amount: saturated_balance(&json!(display_hex(&soft[..32])))?,
            forced_at: u64::try_from(quantity(&forced)?)
                .map_err(|_| Error::Invalid("forced withdrawal timestamp exceeds u64"))?,
            claimable: saturated_balance(&claimable)?,
        }))
    }

    fn network_info(&self) -> &NetworkInfo {
        &self.info
    }
}

fn delta_arrays(deltas: &[(Address, u64)]) -> (Vec<u8>, Vec<u8>) {
    let count = word(deltas.len() as u64);
    let mut addresses = count.to_vec();
    let mut amounts = count.to_vec();
    for &(payer, amount) in deltas {
        addresses.extend(address_word(payer));
        amounts.extend(word(amount));
    }
    (addresses, amounts)
}

fn encode_dynamic_tuple(parts: &[Vec<u8>]) -> Vec<u8> {
    let mut offset = (32 * parts.len()) as u64;
    let mut encoded = Vec::new();
    for part in parts {
        encoded.extend(word(offset));
        offset += part.len() as u64;
    }
    for part in parts {
        encoded.extend(part);
    }
    encoded
}

pub(crate) fn delta_hash(deltas: &[(Address, u64)]) -> Hash {
    let (addresses, amounts) = delta_arrays(deltas);
    keccak(&encode_dynamic_tuple(&[addresses, amounts]))
}

fn transaction_hash(event: &Value) -> Result<String> {
    Ok(display_hex(&hash(&event["transactionHash"])?))
}
fn hash(value: &Value) -> Result<Hash> {
    parse_hex(value.as_str().unwrap_or_default())
}
fn quantity(value: &Value) -> Result<u128> {
    value
        .as_str()
        .and_then(|s| s.strip_prefix("0x"))
        .and_then(|s| u128::from_str_radix(s, 16).ok())
        .ok_or_else(|| Error::Settlement("invalid RPC quantity".into()))
}

fn saturated_balance(value: &Value) -> Result<u64> {
    let raw = value
        .as_str()
        .and_then(|s| s.strip_prefix("0x"))
        .filter(|s| !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| Error::Settlement("invalid RPC balance".into()))?;
    let significant = raw.trim_start_matches('0');
    if significant.len() > 16 {
        return Ok(u64::MAX);
    }
    u64::from_str_radix(
        if significant.is_empty() {
            "0"
        } else {
            significant
        },
        16,
    )
    .map_err(|_| Error::Settlement("invalid RPC balance".into()))
}
pub(crate) fn word(value: u64) -> Hash {
    wide(u128::from(value))
}
pub(crate) fn wide(value: u128) -> Hash {
    let mut word = [0; 32];
    word[16..].copy_from_slice(&value.to_be_bytes());
    word
}
pub(crate) fn address_word(address: Address) -> Hash {
    let mut word = [0; 32];
    word[12..].copy_from_slice(&address);
    word
}
fn calldata(signature: &str, words: &[Hash]) -> Vec<u8> {
    let mut data = keccak(signature.as_bytes())[..4].to_vec();
    data.extend(words.iter().flatten());
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_escrow_balances_to_admission_capacity() {
        assert_eq!(saturated_balance(&json!("0x0000")).unwrap(), 0);
        assert_eq!(
            saturated_balance(&json!("0x8000000000000000")).unwrap(),
            1 << 63
        );
        assert_eq!(
            saturated_balance(&json!(format!("0x{:064x}", 19_000_000_000_000_000_000u128)))
                .unwrap(),
            u64::MAX
        );
        assert_eq!(
            saturated_balance(&json!("0xffffffffffffffff")).unwrap(),
            u64::MAX
        );
        assert_eq!(
            saturated_balance(&json!("0x10000000000000000")).unwrap(),
            u64::MAX
        );
        assert_eq!(
            saturated_balance(&json!(format!("0x{}", "f".repeat(64)))).unwrap(),
            u64::MAX
        );
        assert!(saturated_balance(&json!("0x1000000000000000g")).is_err());
        assert!(saturated_balance(&json!(format!("0x{}", "f".repeat(65)))).is_err());
    }

    #[tokio::test]
    async fn saturates_aggregate_and_payer_token_balance_reads() {
        use axum::{routing::post, Json, Router};

        let token = [1; 20];
        let escrow = [2; 20];
        let payer = [3; 20];
        let large_balance = wide(19_000_000_000_000_000_000);
        let maximal_balance = [u8::MAX; 32];
        let soft = [large_balance, word(2), word(3)].concat();
        let results = BTreeMap::from([
            (
                display_hex(&calldata("token()", &[])),
                (escrow, display_hex(&address_word(token))),
            ),
            (
                display_hex(&calldata("unallocatedEscrow()", &[])),
                (escrow, display_hex(&maximal_balance)),
            ),
            (
                display_hex(&calldata("payerEscrow(address)", &[address_word(payer)])),
                (escrow, display_hex(&large_balance)),
            ),
            (
                display_hex(&calldata(
                    "softWithdrawals(address)",
                    &[address_word(payer)],
                )),
                (escrow, display_hex(&soft)),
            ),
            (
                display_hex(&calldata(
                    "forcedWithdrawRequestedAt(address)",
                    &[address_word(payer)],
                )),
                (escrow, display_hex(&word(42))),
            ),
            (
                display_hex(&calldata(
                    "claimableWithdrawals(address)",
                    &[address_word(payer)],
                )),
                (escrow, display_hex(&large_balance)),
            ),
            (
                display_hex(&calldata("balanceOf(address)", &[address_word(payer)])),
                (token, display_hex(&maximal_balance)),
            ),
        ]);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let router = Router::new().route(
                "/",
                post(move |Json(request): Json<Value>| {
                    let result = match request["method"].as_str().unwrap() {
                        "eth_chainId" => "0x128",
                        "eth_getCode" => "0x01",
                        "eth_call" => {
                            let call = &request["params"][0];
                            let (to, result) = &results[call["data"].as_str().unwrap()];
                            assert_eq!(call["to"], display_hex(to));
                            result
                        }
                        _ => panic!("unexpected RPC request: {request}"),
                    };
                    let response =
                        Json(json!({"jsonrpc":"2.0","id":request["id"],"result":result}));
                    async move { response }
                }),
            );
            axum::serve(listener, router).await.unwrap();
        });

        let network = NetworkInfo::new(296, escrow)
            .with_token(display_hex(&token), token)
            .unwrap();
        let settlement = EvmMerkleSettlement::connect(url, network, [1; 32])
            .await
            .unwrap();
        assert_eq!(settlement.escrow_balance().await.unwrap(), u64::MAX);
        assert_eq!(settlement.account_balance(payer).await.unwrap(), u64::MAX);
        let funding = settlement.payer_escrow(payer).await.unwrap().unwrap();
        assert_eq!(funding.balance, u64::MAX);
        assert_eq!(funding.soft_amount, u64::MAX);
        assert_eq!(funding.claimable, u64::MAX);
        assert_eq!(funding.forced_at, 42);
        server.abort();
    }

    #[test]
    fn converts_hedera_weibars_only_at_rpc_boundary() {
        let hedera = NetworkInfo::new(296, [0; 20]);
        assert_eq!(hedera.rpc_value(100_000_000), 1_000_000_000_000_000_000);
        assert_eq!(
            hedera.tinybars(1_000_000_000_000_000_000).unwrap(),
            100_000_000
        );
        assert_eq!(hedera.rpc_value(1), 10_000_000_000);
        assert!(hedera.tinybars(1).is_err());
        let local = NetworkInfo::new(31337, [0; 20]);
        assert_eq!(local.rpc_value(100_000_000), 100_000_000);
        assert_eq!(local.tinybars(100_000_000).unwrap(), 100_000_000);
    }
}
