use crate::{display_hex, settlement::NetworkInfo, Error, Hash, Manifest, Result};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    path::PathBuf,
    process::Stdio,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::process::Command;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditAttempt {
    pub topic_id: String,
    pub transaction_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditRecord {
    pub topic_id: String,
    pub sequence_number: u64,
    pub consensus_timestamp: String,
    pub running_hash: String,
    pub transaction_id: String,
    pub message_json: String,
}

impl AuditRecord {
    pub fn matches(&self, attempt: &AuditAttempt, message: &str) -> bool {
        self.topic_id == attempt.topic_id
            && self.transaction_id == attempt.transaction_id
            && self.message_json == message
            && self.sequence_number > 0
            && !self.consensus_timestamp.is_empty()
            && !self.running_hash.is_empty()
    }

    pub fn state(&self) -> serde_json::Value {
        let mut state = json!(self);
        state["hashscan_topic_url"] = json!(format!(
            "https://hashscan.io/testnet/topic/{}",
            self.topic_id
        ));
        state["hashscan_message_url"] =
            json!(self
                .transaction_id
                .split_once('@')
                .map(|(account, start)| format!(
                    "https://hashscan.io/testnet/transaction/{account}-{}",
                    start.replace('.', "-")
                )));
        state["mirror_node_message_url"] = json!(format!(
            "https://testnet.mirrornode.hedera.com/api/v1/topics/{}/messages/{}",
            self.topic_id, self.sequence_number
        ));
        state
    }
}

pub fn close_message(manifest: &Manifest, network: &NetworkInfo, da_hash: Option<&Hash>) -> String {
    let mut message = json!({
        "v": 1,
        "epoch": manifest.epoch,
        "claimRoot": display_hex(&manifest.claim_root),
        "matrixRoot": display_hex(&manifest.matrix_root),
        "totalPayoutTinybars": manifest.total_payout.to_string(),
        "activePairs": manifest.active_pairs,
        "escrow": display_hex(&network.escrow),
        "chainId": network.chain_id,
    });
    if let Some(hash) = da_hash {
        message["daHash"] = json!(display_hex(hash));
    }
    if network.token.is_some() {
        message
            .as_object_mut()
            .unwrap()
            .remove("totalPayoutTinybars");
        message["asset"] = json!(network.asset);
        message["totalPayoutBaseUnits"] = json!(manifest.total_payout.to_string());
    }
    message.to_string()
}

#[async_trait]
pub trait AuditSink: Send + Sync {
    fn topic_id(&self) -> Option<&str> {
        None
    }

    fn prepare(&self) -> Result<Option<AuditAttempt>> {
        Ok(None)
    }

    async fn record_close(&self, _: &AuditAttempt, _: &str) -> Result<AuditRecord> {
        Err(Error::Conflict(
            "audit sink unavailable for pending transaction",
        ))
    }
}

pub struct NoopAuditSink;
impl AuditSink for NoopAuditSink {}

pub struct HcsAuditSink {
    topic_id: String,
    operator_id: String,
    key: [u8; 32],
    helper: PathBuf,
}

impl HcsAuditSink {
    pub fn new(
        topic_id: String,
        operator_id: String,
        key: [u8; 32],
        helper: PathBuf,
    ) -> Result<Self> {
        let valid_id = |id: &str| {
            id.split('.').count() == 3
                && id
                    .split('.')
                    .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        };
        if !valid_id(&topic_id) || !valid_id(&operator_id) {
            return Err(Error::Invalid(
                "HCS topic and operator need numeric Hedera entity IDs",
            ));
        }
        if !helper.is_file() {
            return Err(Error::Invalid("HCS helper script not found"));
        }
        Ok(Self {
            topic_id,
            operator_id,
            key,
            helper,
        })
    }
}

#[async_trait]
impl AuditSink for HcsAuditSink {
    fn topic_id(&self) -> Option<&str> {
        Some(&self.topic_id)
    }

    fn prepare(&self) -> Result<Option<AuditAttempt>> {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Invalid("invalid system clock"))?
            .saturating_sub(Duration::from_secs(5));
        Ok(Some(AuditAttempt {
            topic_id: self.topic_id.clone(),
            transaction_id: format!(
                "{}@{}.{:09}",
                self.operator_id,
                timestamp.as_secs(),
                timestamp.subsec_nanos()
            ),
        }))
    }

    async fn record_close(&self, attempt: &AuditAttempt, message: &str) -> Result<AuditRecord> {
        let mut command = Command::new("node");
        command
            .arg(&self.helper)
            .args([
                "submit",
                &attempt.topic_id,
                &attempt.transaction_id,
                message,
            ])
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("BAJILLION_HCS_OPERATOR_ID", &self.operator_id)
            .env("BAJILLION_HCS_KEY", hex::encode(self.key))
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let output = tokio::time::timeout(Duration::from_secs(65), command.output())
            .await
            .map_err(|_| Error::Settlement("HCS helper timed out; retry the same epoch".into()))?
            .map_err(|_| Error::Settlement("could not run HCS helper".into()))?;
        if output.status.code() == Some(2) {
            return Err(Error::Settlement(
                "unverified HCS transaction belongs to a different payer; restore the original payer to retry".into(),
            ));
        }
        if !output.status.success() {
            return Err(Error::Settlement(format!(
                "HCS transaction {} is not verified; retry the same epoch",
                attempt.transaction_id
            )));
        }
        serde_json::from_slice(&output.stdout)
            .map_err(|_| Error::Settlement("HCS helper returned invalid evidence".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_v1_message_uses_tinybars_without_numeric_rounding() {
        let manifest = Manifest {
            epoch: 2,
            matrix_root: [2; 32],
            claim_root: [1; 32],
            total_payout: u64::MAX as u128 + 1,
            active_pairs: 5,
            payouts: vec![],
            payer_debits: vec![],
            withdrawals: vec![],
        };
        let message = close_message(&manifest, &NetworkInfo::new(296, [3; 20]), None);
        assert_eq!(
            message,
            format!(
                r#"{{"activePairs":5,"chainId":296,"claimRoot":"0x{}","epoch":2,"escrow":"0x{}","matrixRoot":"0x{}","totalPayoutTinybars":"18446744073709551616","v":1}}"#,
                "01".repeat(32),
                "03".repeat(20),
                "02".repeat(32),
            )
        );
        assert!(message.len() <= 1024);
    }
}
