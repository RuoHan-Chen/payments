use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

/// Most swap growth tolerated during a harness run.
const MAX_SWAP_GROWTH_BYTES: u64 = 2 << 30;

/// Samples this process's resident memory and system swap use on a background thread and
/// raises a stop flag when either crosses its limit. The harness is a single process, so this is the whole process tree.
pub struct Watchdog {
    peak_rss: Arc<AtomicU64>,
    over_limit: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Watchdog {
    pub fn start(max_rss_bytes: u64, interval: Duration) -> Self {
        let peak_rss = Arc::new(AtomicU64::new(0));
        let over_limit = Arc::new(AtomicBool::new(false));
        let shutdown = Arc::new(AtomicBool::new(false));
        let (peak, over, stop) = (peak_rss.clone(), over_limit.clone(), shutdown.clone());
        let handle = std::thread::spawn(move || {
            let pid = Pid::from_u32(std::process::id());
            let mut system = System::new();
            system.refresh_memory();
            let initial_swap = system.used_swap();
            while !stop.load(Ordering::Relaxed) {
                system.refresh_processes_specifics(
                    ProcessesToUpdate::Some(&[pid]),
                    false,
                    ProcessRefreshKind::nothing().with_memory(),
                );
                if let Some(process) = system.process(pid) {
                    let rss = process.memory();
                    peak.fetch_max(rss, Ordering::Relaxed);
                    if rss > max_rss_bytes {
                        over.store(true, Ordering::Relaxed);
                    }
                }
                system.refresh_memory();
                if system.used_swap().saturating_sub(initial_swap) > MAX_SWAP_GROWTH_BYTES {
                    over.store(true, Ordering::Relaxed);
                }
                std::thread::sleep(interval);
            }
        });
        Self {
            peak_rss,
            over_limit,
            shutdown,
            handle: Some(handle),
        }
    }

    /// Starts a new peak-memory window and returns the previous peak. Memory is also read here,
    /// so a window shorter than the sampling interval still reports a value.
    pub fn take_peak_rss(&self) -> u64 {
        let pid = Pid::from_u32(std::process::id());
        let mut system = System::new();
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            false,
            ProcessRefreshKind::nothing().with_memory(),
        );
        let now = system.process(pid).map_or(0, |process| process.memory());
        self.peak_rss.swap(0, Ordering::Relaxed).max(now)
    }

    pub fn over_limit(&self) -> bool {
        self.over_limit.load(Ordering::Relaxed)
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}
