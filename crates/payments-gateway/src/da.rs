use crate::{display_hex, parse_hex, registry::Registry, Error, Hash, Manifest, Result};
use commonware_codec::Encode;
use payments_commonware::approval::SignedClose;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DaCloseBundle {
    pub da_hash: String,
    pub body: CloseBundleBody,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloseBundleBody {
    pub context: ClearingContext,
    pub prev_epoch: u64,
    pub prev_matrix_root: Hash,
    pub previous_close: Option<String>,
    pub close: String,
    pub manifest: Manifest,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClearingContext {
    pub chain_id: u64,
    pub escrow_address: crate::Address,
    pub operator: [u8; 32],
    pub namespace: String,
    pub registry_snapshot: Registry,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_asset: Option<String>,
}

impl DaCloseBundle {
    pub fn new(body: CloseBundleBody) -> Result<Self> {
        let da_hash = display_hex(&body.hash()?);
        Ok(Self { da_hash, body })
    }

    pub fn verify_hash(&self) -> Result<Hash> {
        let hash = self.body.hash()?;
        if self.da_hash != display_hex(&hash) {
            return Err(Error::Conflict("DA bundle hash mismatch"));
        }
        Ok(hash)
    }
}

impl CloseBundleBody {
    fn hash(&self) -> Result<Hash> {
        let mut body = serde_json::to_value(self)?;
        body.sort_all_objects();
        Ok(Sha256::digest(serde_json::to_vec(&body)?).into())
    }
}

pub(crate) fn encode_close(close: &SignedClose) -> String {
    display_hex(&close.encode())
}

pub struct DaStore(PathBuf);

impl DaStore {
    pub fn alongside(journal: &Path) -> Self {
        Self(journal.with_file_name("da"))
    }

    pub fn put(&self, bundle: &DaCloseBundle) -> Result<Hash> {
        let hash = bundle.verify_hash()?;
        fs::create_dir_all(&self.0)?;
        let parent = self
            .0
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::File::open(parent)?.sync_all()?;
        let path = self.path(hash);
        if path.exists() {
            self.get(hash)?;
            return Ok(hash);
        }
        let temp = self.0.join(format!(
            ".{}.{}.tmp",
            hex::encode(hash),
            rand::random::<u64>()
        ));
        use std::io::Write;
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temp)?;
        file.write_all(&serde_json::to_vec(bundle)?)?;
        file.sync_all()?;
        fs::rename(temp, path)?;
        fs::File::open(&self.0)?.sync_all()?;
        Ok(hash)
    }

    pub fn get(&self, hash: Hash) -> Result<DaCloseBundle> {
        let bytes = fs::read(self.path(hash)).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                Error::NotFound("DA bundle")
            } else {
                error.into()
            }
        })?;
        let bundle: DaCloseBundle = serde_json::from_slice(&bytes)?;
        if bundle.verify_hash()? != hash {
            return Err(Error::Conflict("DA file does not match requested hash"));
        }
        Ok(bundle)
    }

    fn path(&self, hash: Hash) -> PathBuf {
        self.0.join(format!("{}.json", hex::encode(hash)))
    }
}

pub fn decode_hash(hash: &str) -> Result<Hash> {
    parse_hex(hash)
}
