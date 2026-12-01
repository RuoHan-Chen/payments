use serde::{Deserialize, Serialize};
use std::error::Error;
use std::fmt;
use std::fs;
use std::path::Path;

const DEFAULT_ACCOUNTS: u32 = 10_000;
const DEFAULT_INITIAL_BALANCE: u64 = 10_000;
const DEFAULT_AMOUNT_MIN: u64 = 1;
const DEFAULT_AMOUNT_MAX: u64 = 100;
const DEFAULT_REJECTION_PPM: u32 = 10_000;
const DEFAULT_CHECKPOINT_INTERVAL: u64 = 1_000;
const MAX_ACCOUNTS: u32 = 10_000_000;
const MAX_PAYMENTS: u64 = 10_000_000;
const MAX_PAIRS: u32 = 1_000_000;
const MAX_REJECTION_PPM: u32 = 1_000_000;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Workload {
    #[default]
    Uniform,
    RepeatedPairs {
        pairs: u32,
    },
    /// Uniform payers. A payment goes to one of the first `recipients` accounts with
    /// probability `hot_share_ppm`, and to a uniform payee otherwise.
    HotRecipient {
        recipients: u32,
        hot_share_ppm: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    pub seed: u64,
    #[serde(default = "default_accounts")]
    pub accounts: u32,
    pub payments: u64,
    #[serde(default = "default_initial_balance")]
    pub initial_balance: u64,
    /// Amount bounds apply to valid generated payments; injected insufficient-funds records may exceed them.
    #[serde(default = "default_amount_min")]
    pub amount_min: u64,
    #[serde(default = "default_amount_max")]
    pub amount_max: u64,
    #[serde(default)]
    pub workload: Workload,
    #[serde(default = "default_rejection_ppm")]
    pub rejection_ppm: u32,
    #[serde(default = "default_checkpoint_interval")]
    pub checkpoint_interval: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScenarioError(String);

impl fmt::Display for ScenarioError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl Error for ScenarioError {}

impl Scenario {
    pub fn new(seed: u64, payments: u64) -> Self {
        Self {
            seed,
            accounts: DEFAULT_ACCOUNTS,
            payments,
            initial_balance: DEFAULT_INITIAL_BALANCE,
            amount_min: DEFAULT_AMOUNT_MIN,
            amount_max: DEFAULT_AMOUNT_MAX,
            workload: Workload::Uniform,
            rejection_ppm: DEFAULT_REJECTION_PPM,
            checkpoint_interval: DEFAULT_CHECKPOINT_INTERVAL,
        }
    }

    pub fn from_toml(contents: &str) -> Result<Self, ScenarioError> {
        let scenario: Self =
            toml::from_str(contents).map_err(|error| ScenarioError(error.to_string()))?;
        scenario.validate()?;
        Ok(scenario)
    }

    pub fn load(path: impl AsRef<Path>) -> Result<Self, ScenarioError> {
        let contents = fs::read_to_string(path.as_ref())
            .map_err(|error| ScenarioError(format!("{}: {error}", path.as_ref().display())))?;
        Self::from_toml(&contents)
    }

    pub fn validate(&self) -> Result<(), ScenarioError> {
        if self.accounts < 2 {
            return Err(ScenarioError("accounts must be at least 2".to_string()));
        }
        if self.accounts > MAX_ACCOUNTS {
            return Err(ScenarioError(format!(
                "accounts must be at most {MAX_ACCOUNTS}"
            )));
        }
        if self.payments > MAX_PAYMENTS {
            return Err(ScenarioError(format!(
                "payments must be at most {MAX_PAYMENTS}"
            )));
        }
        if self.amount_min == 0 {
            return Err(ScenarioError("amount_min must be positive".to_string()));
        }
        if self.amount_min > self.amount_max {
            return Err(ScenarioError(
                "amount_min must not exceed amount_max".to_string(),
            ));
        }
        if self.checkpoint_interval == 0 {
            return Err(ScenarioError(
                "checkpoint_interval must be positive".to_string(),
            ));
        }
        if self.rejection_ppm > MAX_REJECTION_PPM {
            return Err(ScenarioError(format!(
                "rejection_ppm must be at most {MAX_REJECTION_PPM}"
            )));
        }
        if let Workload::HotRecipient {
            recipients,
            hot_share_ppm,
        } = &self.workload
        {
            if *recipients == 0 || *recipients >= self.accounts {
                return Err(ScenarioError(
                    "hot_recipient needs between 1 and accounts - 1 recipients".to_string(),
                ));
            }
            if *hot_share_ppm > MAX_REJECTION_PPM {
                return Err(ScenarioError(
                    "hot_share_ppm must be at most 1000000".to_string(),
                ));
            }
        }
        if let Workload::RepeatedPairs { pairs } = &self.workload {
            if *pairs == 0 {
                return Err(ScenarioError(
                    "repeated_pairs requires at least one pair".to_string(),
                ));
            }
            if *pairs > MAX_PAIRS {
                return Err(ScenarioError(format!("pairs must be at most {MAX_PAIRS}")));
            }
            let available_pairs =
                u64::from(self.accounts) * u64::from(self.accounts.saturating_sub(1));
            if u64::from(*pairs) > available_pairs {
                return Err(ScenarioError(format!(
                    "pairs must not exceed {available_pairs} distinct account pairs"
                )));
            }
        }
        Ok(())
    }
}

fn default_accounts() -> u32 {
    DEFAULT_ACCOUNTS
}

fn default_initial_balance() -> u64 {
    DEFAULT_INITIAL_BALANCE
}

fn default_amount_min() -> u64 {
    DEFAULT_AMOUNT_MIN
}

fn default_amount_max() -> u64 {
    DEFAULT_AMOUNT_MAX
}

fn default_rejection_ppm() -> u32 {
    DEFAULT_REJECTION_PPM
}

fn default_checkpoint_interval() -> u64 {
    DEFAULT_CHECKPOINT_INTERVAL
}
