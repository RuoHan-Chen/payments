use crate::{
    audit::{AuditAttempt, AuditRecord},
    committee::CommitteeAttestation,
    registry::Registry,
    x402::Requirements,
    Address, Error, Hash, Manifest, Result,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::Path,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    pub registry: Registry,
    pub operator: [u8; 32],
    pub namespace_hash: Hash,
    pub chain_id: u64,
    pub escrow: Address,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_asset: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quote {
    pub accepted: Requirements,
    pub page: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Accepted {
    pub key: String,
    pub quote_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<Box<Quote>>,
    pub fingerprint: Hash,
    pub agent: String,
    pub publisher: String,
    pub amount: u64,
    pub request_b64: String,
    pub receipt_b64: String,
    pub payment_response: String,
    pub page: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Event {
    Open {
        epoch: u64,
        config: Config,
    },
    EngineWalInitialized {
        lanes: usize,
    },
    Quoted(Quote),
    Accepted(Accepted),
    Frozen {
        epoch: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lane_cutoff: Option<Vec<u64>>,
    },
    Validated {
        manifest: Manifest,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        da_hash: Option<Hash>,
    },
    AuditPrepared {
        epoch: u64,
        attempt: AuditAttempt,
    },
    Audited {
        epoch: u64,
        record: AuditRecord,
    },
    CommitteeAttested {
        epoch: u64,
        attestation: CommitteeAttestation,
    },
    Submitted {
        epoch: u64,
        tx_hash: Option<String>,
    },
    RootCommitted {
        epoch: u64,
        tx_hash: String,
    },
    Paid {
        epoch: u64,
        publisher: Address,
        tx_hash: String,
    },
}

pub struct Journal {
    file: File,
    failed: bool,
}

impl Journal {
    pub fn open(path: &Path) -> Result<(Self, Vec<Event>)> {
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .read(true)
            .open(path)?;
        file.try_lock()
            .map_err(|_| Error::Conflict("journal is already open"))?;
        File::open(
            path.parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new(".")),
        )?
        .sync_all()?;
        let mut reader = BufReader::new(&file);
        let mut events = Vec::new();
        let mut valid_len = 0u64;
        let mut line = Vec::new();
        loop {
            line.clear();
            if reader.read_until(b'\n', &mut line)? == 0 {
                break;
            }
            if line.last() != Some(&b'\n') {
                // Only a torn final write is discarded; a complete corrupt event is an error.
                file.set_len(valid_len)?;
                file.sync_all()?;
                break;
            }
            events.push(serde_json::from_slice(&line)?);
            valid_len += line.len() as u64;
        }
        Ok((
            Self {
                file,
                failed: false,
            },
            events,
        ))
    }

    pub fn append(&mut self, event: &Event) -> Result<()> {
        if self.failed {
            return Err(Error::Conflict("journal needs to be reopened"));
        }
        let mut line = serde_json::to_vec(event)?;
        line.push(b'\n');
        if let Err(error) = self
            .file
            .write_all(&line)
            .and_then(|()| self.file.sync_data())
        {
            self.failed = true;
            return Err(error.into());
        }
        Ok(())
    }
}
