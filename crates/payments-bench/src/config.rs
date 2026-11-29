use payments_core::Scenario;
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BenchConfig {
    pub name: String,
    /// Scenario files, relative to the configuration file.
    pub scenarios: Vec<PathBuf>,
    /// Also run the partial Bajillion adapter (partial native-guarantee: signature work kept, no QMDB).
    #[serde(default)]
    pub bajillion: bool,
    /// Also run the local model of Circle Gateway's published mechanism. It is a model, not
    /// Circle's service.
    #[serde(default)]
    pub gateway_model: bool,
    /// Signature-verification group sizes to run. 1 checks each signature on submit; larger
    /// values batch-verify that many payments before admitting them in order. Strategies
    /// without a grouped check run only at 1.
    #[serde(default = "default_verify_batches")]
    pub verify_batches: Vec<usize>,
    /// Worker counts to run. 1 runs sequentially on the calling thread; larger values parallelize
    /// stateless cryptographic work across that many workers while keeping admission ordered.
    #[serde(default = "default_workers")]
    pub workers: Vec<u32>,
    /// Accepted payments per close for the batched strategies.
    #[serde(default = "default_batch_size")]
    pub batch_size: usize,
    /// When false, `submit` stays strictly single-threaded per payment (avoiding chunk-barrier
    /// submit p99 overhead) while `close` and `apply` still use the configured `workers`.
    #[serde(default = "default_parallel_submit")]
    pub parallel_submit: bool,
    #[serde(default = "default_warmups")]
    pub warmups: u32,
    #[serde(default = "default_repetitions")]
    pub repetitions: u32,
    /// Seeds the per-repetition strategy order.
    #[serde(default)]
    pub order_seed: u64,
    #[serde(default)]
    pub limits: Limits,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub max_rss_gib: f64,
    /// Longest measured interval for one strategy run.
    pub max_run_seconds: f64,
    pub rss_sample_interval_ms: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_rss_gib: 12.0,
            max_run_seconds: 60.0,
            rss_sample_interval_ms: 100,
        }
    }
}

fn default_verify_batches() -> Vec<usize> {
    vec![1]
}

fn default_workers() -> Vec<u32> {
    vec![1]
}

fn default_parallel_submit() -> bool {
    true
}

fn default_batch_size() -> usize {
    1_000
}

fn default_warmups() -> u32 {
    1
}

fn default_repetitions() -> u32 {
    5
}

impl BenchConfig {
    pub fn load(path: &Path) -> Result<Self, Box<dyn Error>> {
        let config: Self = toml::from_str(&std::fs::read_to_string(path)?)?;
        if config.scenarios.is_empty() {
            return Err("at least one scenario is required".into());
        }
        if config.verify_batches.is_empty() || config.verify_batches.contains(&0) {
            return Err("verify_batches must hold positive group sizes".into());
        }
        if config.workers.is_empty() || config.workers.contains(&0) {
            return Err("workers must hold positive worker counts".into());
        }
        if config.batch_size == 0 || config.repetitions == 0 {
            return Err("batch_size and repetitions must be positive".into());
        }
        let limits = &config.limits;
        if !(limits.max_rss_gib > 0.0 && limits.max_rss_gib <= 12.0) {
            return Err("limits.max_rss_gib must be in (0, 12]".into());
        }
        if !(limits.max_run_seconds > 0.0 && limits.max_run_seconds <= 60.0) {
            return Err("limits.max_run_seconds must be in (0, 60]".into());
        }
        if limits.rss_sample_interval_ms == 0 || limits.rss_sample_interval_ms > 1_000 {
            return Err("limits.rss_sample_interval_ms must be in 1..=1000".into());
        }
        Ok(config)
    }

    /// Loads every scenario, resolving paths against the configuration file's directory.
    pub fn load_scenarios(
        &self,
        config_path: &Path,
    ) -> Result<Vec<(String, Scenario)>, Box<dyn Error>> {
        let base = config_path.parent().unwrap_or(Path::new("."));
        self.scenarios
            .iter()
            .map(|relative| {
                let name = relative
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .ok_or("scenario path has no file name")?
                    .to_string();
                Ok((name, Scenario::load(base.join(relative))?))
            })
            .collect()
    }
}
