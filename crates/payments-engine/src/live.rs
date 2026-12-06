use commonware_clearing::bajillion::{Namespace, Receipt, Row};
use commonware_codec::{Copying, Decode, Encode};
use commonware_cryptography::{
    ed25519::{PrivateKey, PublicKey},
    sha256::Digest,
    Sha256, Signer,
};
use payments_commonware::approval::{
    admit_and_countersign, request_matches, verify_request, Approved, SignedRequest,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256 as Checksum};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    sync::{mpsc, Arc, RwLock},
    thread,
};

type SenderRows = BTreeMap<PublicKey, Arc<Approved>>;
pub type PaymentReceipt = Receipt<PublicKey, PublicKey, Digest, u64>;

pub struct LiveEngineConfig {
    pub operator: PrivateKey,
    pub namespace: Vec<u8>,
    pub lanes: usize,
    pub wal_dir: PathBuf,
    pub require_existing_wal: bool,
}

#[derive(Debug)]
pub enum LiveError {
    Binding,
    Signature,
    Stale,
    Unavailable,
    Frozen,
    Receipt,
    Storage(io::Error),
}

pub struct PaymentRequest {
    pub epoch: u64,
    pub payer: PublicKey,
    pub payee: PublicKey,
    pub amount: u64,
    pub signed: Vec<u8>,
    pub previous: Digest,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WalRecord {
    pub sequence: u64,
    pub epoch: u64,
    pub acknowledgement: Vec<u8>,
    pub receipt: Vec<u8>,
    pub metadata: Value,
}

#[derive(Serialize, Deserialize)]
struct Frame {
    record: WalRecord,
    checksum: [u8; 32],
}

fn checksum(record: &WalRecord) -> io::Result<[u8; 32]> {
    Ok(Checksum::digest(serde_json::to_vec(record)?).into())
}

pub struct LaneWal {
    file: File,
    sequence: u64,
}

impl LaneWal {
    fn recover(path: &Path, create: bool) -> io::Result<(Self, Vec<WalRecord>)> {
        let file = OpenOptions::new()
            .create(create)
            .read(true)
            .append(true)
            .open(path)?;
        file.try_lock().map_err(io::Error::other)?;
        let mut reader = BufReader::new(&file);
        let mut records = Vec::<WalRecord>::new();
        let mut offset = 0;
        let mut line = Vec::new();
        loop {
            line.clear();
            if reader.read_until(b'\n', &mut line)? == 0 {
                break;
            }
            if line.last() != Some(&b'\n') {
                file.set_len(offset)?;
                file.sync_data()?;
                break;
            }
            let frame: Frame = serde_json::from_slice(&line)?;
            if frame.record.sequence != records.len() as u64 + 1
                || records.last().is_some_and(|r| r.epoch > frame.record.epoch)
                || checksum(&frame.record)? != frame.checksum
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid lane WAL sequence or checksum",
                ));
            }
            offset += line.len() as u64;
            records.push(frame.record);
        }
        Ok((
            Self {
                file,
                sequence: records.len() as u64,
            },
            records,
        ))
    }

    fn append(
        &mut self,
        epoch: u64,
        approved: &Approved,
        receipt: &PaymentReceipt,
        metadata: Value,
    ) -> io::Result<()> {
        let sequence = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| io::Error::other("lane WAL sequence overflow"))?;
        let record = WalRecord {
            sequence,
            epoch,
            metadata,
            acknowledgement: approved.acknowledgement.encode().to_vec(),
            receipt: receipt.encode().to_vec(),
        };
        let mut line = serde_json::to_vec(&Frame {
            checksum: checksum(&record)?,
            record,
        })?;
        line.push(b'\n');
        self.file.write_all(&line)?;
        self.file.sync_data()?;
        self.sequence = sequence;
        Ok(())
    }
}

pub fn sender_lane(sender: &PublicKey, lanes: usize) -> usize {
    let digest = Checksum::digest(sender.as_ref());
    (u64::from_be_bytes(digest[..8].try_into().unwrap()) % lanes as u64) as usize
}

pub struct Recovery {
    config: LiveEngineConfig,
    wals: Vec<LaneWal>,
    pub records: Vec<Vec<WalRecord>>,
}

impl Recovery {
    pub fn validate_cutoff(&self, epoch: u64, cutoff: &[u64]) -> io::Result<()> {
        if cutoff.len() != self.records.len()
            || self.records.iter().zip(cutoff).any(|(records, &seq)| {
                records.partition_point(|record| record.epoch <= epoch) as u64 != seq
            })
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "frozen epoch cutoff does not match lane WAL records",
            ));
        }
        Ok(())
    }

    pub fn start(self, epoch: u64, frozen: bool, senders: SenderRows) -> io::Result<LiveEngine> {
        let count = self.wals.len();
        let mut states = vec![SenderRows::new(); count];
        for (key, approved) in senders {
            states[sender_lane(&key, count)].insert(key, approved);
        }
        let mut lanes = Vec::with_capacity(count);
        let mut joins = Vec::with_capacity(count);
        let mut stats = Vec::with_capacity(count);
        for (id, (wal, state)) in self.wals.into_iter().zip(states).enumerate() {
            let (tx, rx) = mpsc::sync_channel(64);
            let stats_lane = Arc::new(std::sync::atomic::AtomicU64::new(wal.sequence));
            stats.push(stats_lane.clone());
            let operator = self.config.operator.clone();
            let namespace = Namespace::new(&self.config.namespace);
            joins.push(
                thread::Builder::new()
                    .name(format!("live-lane-{id}"))
                    .spawn(move || {
                        let mut lane = Lane {
                            wal,
                            state,
                            operator,
                            namespace,
                            stats: stats_lane,
                            failed: false,
                        };
                        while let Ok(job) = rx.recv() {
                            let job: Job = job;
                            job(&mut lane);
                        }
                    })?,
            );
            lanes.push(tx);
        }
        Ok(LiveEngine {
            lanes,
            joins,
            stats,
            epoch: RwLock::new((epoch, frozen)),
        })
    }
}

type Job = Box<dyn FnOnce(&mut Lane) + Send>;

pub struct LiveApproval {
    pub approved: Arc<Approved>,
    pub receipt: PaymentReceipt,
    pub metadata: Value,
}

struct Lane {
    wal: LaneWal,
    state: SenderRows,
    operator: PrivateKey,
    namespace: Namespace,
    stats: Arc<std::sync::atomic::AtomicU64>,
    failed: bool,
}

impl Lane {
    fn admit(
        &mut self,
        payment: PaymentRequest,
        encode: impl FnOnce(&Approved, &PaymentReceipt) -> Result<Value, LiveError>,
    ) -> Result<LiveApproval, LiveError> {
        if self.failed {
            return Err(LiveError::Unavailable);
        }
        let req = SignedRequest::decode_cfg(Copying(&payment.signed), &1)
            .map_err(|_| LiveError::Binding)?;
        if req.epoch != payment.epoch
            || !request_matches(&req, &payment.payer, &payment.payee, payment.amount)
        {
            return Err(LiveError::Binding);
        }
        let verified =
            verify_request(&req, &self.namespace, payment.epoch).ok_or(LiveError::Signature)?;
        let latest = self
            .state
            .get(&payment.payer)
            .map(|a| (&a.state, &a.payments));
        let approved = Arc::new(
            admit_and_countersign(
                verified,
                latest,
                &payment.previous,
                &self.operator,
                &self.namespace,
            )
            .ok_or(LiveError::Stale)?,
        );
        let receipt = Receipt::issue::<Sha256>(
            &approved.state,
            &approved.signature,
            &approved.acknowledgement,
            &approved.payments,
            [payment.payee],
        )
        .and_then(|mut receipts| receipts.pop())
        .ok_or(LiveError::Receipt)?;
        if !receipt.verify::<Sha256>(&self.namespace, &self.operator.public_key()) {
            return Err(LiveError::Receipt);
        }
        let metadata = encode(&approved, &receipt)?;
        if let Err(error) = self
            .wal
            .append(payment.epoch, &approved, &receipt, metadata.clone())
        {
            self.failed = true;
            return Err(LiveError::Storage(error));
        }
        self.state.insert(payment.payer, approved.clone());
        self.stats
            .store(self.wal.sequence, std::sync::atomic::Ordering::Relaxed);
        Ok(LiveApproval {
            approved,
            receipt,
            metadata,
        })
    }
}

pub struct FrozenEpoch {
    pub cutoff: Vec<u64>,
    pub rows: Vec<Row<PublicKey, u64>>,
}

pub struct LiveEngine {
    lanes: Vec<mpsc::SyncSender<Job>>,
    joins: Vec<thread::JoinHandle<()>>,
    stats: Vec<Arc<std::sync::atomic::AtomicU64>>,
    epoch: RwLock<(u64, bool)>,
}

impl Drop for LiveEngine {
    fn drop(&mut self) {
        self.lanes.clear();
        for join in self.joins.drain(..) {
            let _ = join.join();
        }
    }
}

impl LiveEngine {
    pub fn recover(config: LiveEngineConfig) -> io::Result<Recovery> {
        if config.lanes == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "at least one live lane is required",
            ));
        }
        if !config.require_existing_wal {
            fs::create_dir_all(&config.wal_dir)?;
        }
        let wal_directory = File::open(&config.wal_dir).map_err(|error| {
            if config.require_existing_wal && error.kind() == io::ErrorKind::NotFound {
                missing_wal(&config.wal_dir)
            } else {
                error
            }
        })?;
        File::open(
            config
                .wal_dir
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new(".")),
        )?
        .sync_all()?;
        let layout = config.wal_dir.join("layout");
        let mut create = false;
        match fs::read_to_string(&layout) {
            Ok(existing) if existing == config.lanes.to_string() => {}
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "lane count does not match existing WAL layout",
                ))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if config.require_existing_wal {
                    return Err(missing_wal(&layout));
                }
                create = true;
            }
            Err(e) => return Err(e),
        }
        let mut wals = Vec::with_capacity(config.lanes);
        let mut records = Vec::with_capacity(config.lanes);
        for id in 0..config.lanes {
            let path = config.wal_dir.join(format!("lane-{id}.wal.jsonl"));
            let (wal, recovered) = LaneWal::recover(&path, create).map_err(|error| {
                if !create && error.kind() == io::ErrorKind::NotFound {
                    missing_wal(&path)
                } else {
                    error
                }
            })?;
            wals.push(wal);
            records.push(recovered);
        }
        if create {
            let temp = config.wal_dir.join("layout.pending");
            let mut file = File::create(&temp)?;
            write!(file, "{}", config.lanes)?;
            file.sync_all()?;
            fs::rename(temp, layout)?;
        }
        wal_directory.sync_all()?;
        Ok(Recovery {
            config,
            wals,
            records,
        })
    }

    pub fn stats(&self) -> Vec<u64> {
        self.stats
            .iter()
            .map(|s| s.load(std::sync::atomic::Ordering::Relaxed))
            .collect()
    }

    pub fn lane_for(&self, payer: &PublicKey) -> usize {
        sender_lane(payer, self.lanes.len())
    }

    pub fn admit(
        &self,
        payment: PaymentRequest,
        encode: impl FnOnce(&Approved, &PaymentReceipt) -> Result<Value, LiveError> + Send + 'static,
    ) -> Result<LiveApproval, LiveError> {
        let epoch = self.epoch.read().map_err(|_| LiveError::Unavailable)?;
        if *epoch != (payment.epoch, false) {
            return Err(LiveError::Frozen);
        }
        let lane = self.lane_for(&payment.payer);
        self.call(lane, move |lane| lane.admit(payment, encode))?
    }

    fn call<T: Send + 'static>(
        &self,
        lane: usize,
        job: impl FnOnce(&mut Lane) -> T + Send + 'static,
    ) -> Result<T, LiveError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.lanes[lane]
            .send(Box::new(move |lane| {
                let _ = tx.send(job(lane));
            }))
            .map_err(|_| LiveError::Unavailable)?;
        rx.recv().map_err(|_| LiveError::Unavailable)
    }

    pub fn freeze_and_drain(&self, epoch: u64) -> Result<FrozenEpoch, LiveError> {
        let mut gate = self.epoch.write().map_err(|_| LiveError::Unavailable)?;
        if gate.0 != epoch {
            return Err(LiveError::Frozen);
        }
        gate.1 = true;
        let mut rows = BTreeMap::new();
        let mut cutoff = Vec::new();
        for id in 0..self.lanes.len() {
            let (sequence, state) = self.call(id, |lane| {
                if lane.failed {
                    Err(LiveError::Unavailable)
                } else {
                    Ok((lane.wal.sequence, lane.state.clone()))
                }
            })??;
            cutoff.push(sequence);
            rows.extend(state.into_iter().map(|(account, approved)| {
                (
                    account.clone(),
                    Row {
                        account,
                        payments: approved.payments.clone(),
                        signature: approved.signature.clone(),
                    },
                )
            }));
        }
        Ok(FrozenEpoch {
            cutoff,
            rows: rows.into_values().collect(),
        })
    }

    pub fn advance(&self, epoch: u64) -> Result<(), LiveError> {
        let mut gate = self.epoch.write().map_err(|_| LiveError::Unavailable)?;
        if !gate.1 || gate.0.checked_add(1) != Some(epoch) {
            return Err(LiveError::Frozen);
        }
        for id in 0..self.lanes.len() {
            self.call(id, |lane| lane.state.clear())?;
        }
        *gate = (epoch, false);
        Ok(())
    }
}

fn missing_wal(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        format!("required lane WAL storage is missing: {}", path.display()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use payments_commonware::approval::Map;

    #[test]
    fn drains_wal_and_checks_durable_cutoffs() {
        let dir = tempfile::tempdir().unwrap();
        let config = || LiveEngineConfig {
            operator: PrivateKey::from_seed(20),
            namespace: b"live-engine-test".to_vec(),
            lanes: 4,
            wal_dir: dir.path().join("lanes"),
            require_existing_wal: false,
        };
        let sender = PrivateKey::from_seed(21);
        let payer = sender.public_key();
        let payee = PrivateKey::from_seed(22).public_key();
        let lane = sender_lane(&payer, 4);
        let previous = Map::empty().root::<Sha256>();
        let request = SignedRequest::states::<Sha256>(
            1,
            payer.clone(),
            Map::new([(payee.clone(), 42)]).unwrap(),
            None,
            &previous,
        )
        .unwrap()
        .sign(&sender, &Namespace::new(&config().namespace));
        let payment = || PaymentRequest {
            epoch: 1,
            payer: payer.clone(),
            payee: payee.clone(),
            amount: 42,
            signed: request.encode().to_vec(),
            previous,
        };
        let engine = LiveEngine::recover(config())
            .unwrap()
            .start(1, false, BTreeMap::new())
            .unwrap();
        let result = engine.admit(payment(), |_, _| Ok(Value::Null)).unwrap();
        let frozen = engine.freeze_and_drain(1).unwrap();
        assert_eq!(frozen.cutoff.iter().sum::<u64>(), 1);
        assert_eq!(frozen.cutoff[lane], 1);
        assert_eq!(frozen.rows[0].account, payer);
        assert!(matches!(
            engine.admit(payment(), |_, _| Ok(Value::Null)),
            Err(LiveError::Frozen)
        ));
        engine.advance(2).unwrap();
        assert!(engine.freeze_and_drain(2).unwrap().rows.is_empty());
        drop(engine);
        let file = config().wal_dir.join(format!("lane-{lane}.wal.jsonl"));
        OpenOptions::new()
            .append(true)
            .open(&file)
            .unwrap()
            .write_all(b"{torn")
            .unwrap();
        let recovered = LiveEngine::recover(config()).unwrap();
        recovered.validate_cutoff(1, &frozen.cutoff).unwrap();
        assert_eq!(
            recovered.records[lane][0].receipt,
            result.receipt.encode().as_ref()
        );
        assert_eq!(
            recovered.records[lane][0].acknowledgement,
            result.approved.acknowledgement.encode().as_ref()
        );
        drop(recovered);
        File::create(file).unwrap();
        let recovered = LiveEngine::recover(config()).unwrap();
        assert!(recovered.validate_cutoff(1, &frozen.cutoff).is_err());
    }
}
