use serde::Serialize;
use std::process::Command;
use sysinfo::System;

/// Where and from what source a result was produced.
#[derive(Clone, Debug, Serialize)]
pub struct Environment {
    pub commit: String,
    pub dirty_worktree: bool,
    pub rust_version: String,
    pub os: String,
    pub hardware: String,
    pub build_profile: &'static str,
}

fn command_output(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

impl Environment {
    pub fn capture() -> Self {
        let mut system = System::new();
        system.refresh_cpu_all();
        system.refresh_memory();
        let cpu = system
            .cpus()
            .first()
            .map(|cpu| cpu.brand().trim().to_string())
            .filter(|brand| !brand.is_empty())
            .unwrap_or_else(|| "unknown CPU".to_string());
        let memory_gib = system.total_memory() as f64 / (1u64 << 30) as f64;
        Self {
            commit: command_output("git", &["rev-parse", "HEAD"])
                .unwrap_or_else(|| "unknown".to_string()),
            dirty_worktree: command_output("git", &["status", "--porcelain"])
                .is_none_or(|status| !status.is_empty()),
            rust_version: command_output("rustc", &["--version"])
                .unwrap_or_else(|| "unknown".to_string()),
            os: format!(
                "{} {} ({})",
                System::name().unwrap_or_else(|| std::env::consts::OS.to_string()),
                System::os_version().unwrap_or_default(),
                std::env::consts::ARCH
            ),
            hardware: format!(
                "{cpu}; {} logical CPUs; {memory_gib:.1} GiB RAM",
                system.cpus().len()
            ),
            build_profile: if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            },
        }
    }
}
