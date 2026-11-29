use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

/// Number of `spin_loop` iterations a worker spins before parking on the condvar.
/// Sequential admission between consecutive chunks takes ~4 us, so spinning briefly avoids
/// Linux futex wakeup latency (~200-400 us) while parking cleanly during `close`/`apply` or idle.
const SPIN_LIMIT: u32 = 8_000;

struct Job {
    /// Type-erased `&(dyn Fn(usize) + Sync)` valid only while `execute` waits for `done`.
    func: AtomicPtr<()>,
    vtable: AtomicPtr<()>,
    count: AtomicUsize,
    generation: AtomicUsize,
    done: AtomicUsize,
    parked: AtomicUsize,
    panicked: AtomicBool,
    shutdown: AtomicBool,
    park_lock: Mutex<usize>,
    park_cv: Condvar,
}

pub(crate) struct SpinPool {
    workers: usize,
    job: Arc<Job>,
    handles: Vec<JoinHandle<()>>,
}

impl SpinPool {
    pub(crate) fn new(workers: usize) -> Self {
        let workers = workers.max(1);
        let job = Arc::new(Job {
            func: AtomicPtr::new(std::ptr::null_mut()),
            vtable: AtomicPtr::new(std::ptr::null_mut()),
            count: AtomicUsize::new(0),
            generation: AtomicUsize::new(0),
            done: AtomicUsize::new(0),
            parked: AtomicUsize::new(0),
            panicked: AtomicBool::new(false),
            shutdown: AtomicBool::new(false),
            park_lock: Mutex::new(0),
            park_cv: Condvar::new(),
        });
        let available = thread::available_parallelism().map_or(1, usize::from);
        let spin_limit = if workers < available { SPIN_LIMIT } else { 256 };
        let mut handles = Vec::with_capacity(workers.saturating_sub(1));
        for worker_id in 1..workers {
            let job = Arc::clone(&job);
            handles.push(thread::spawn(move || {
                worker_loop(worker_id, workers, spin_limit, &job);
            }));
        }
        Self {
            workers,
            job,
            handles,
        }
    }

    /// Runs `f(index)` for every `index` in `0..count` across `self.workers` threads (the calling
    /// thread participates as worker 0) and blocks until all indices have completed.
    ///
    /// Takes `&mut self` so Rust's borrow checker enforces exclusive dispatch for the shared job
    /// slots at compile time. If any worker panics, all workers still complete and this method
    /// panics after the barrier rather than hanging.
    pub(crate) fn execute<F>(&mut self, count: usize, f: F)
    where
        F: Fn(usize) + Sync,
    {
        if count == 0 {
            return;
        }
        if self.workers <= 1 || count == 1 {
            for index in 0..count {
                f(index);
            }
            return;
        }
        let trait_obj: &(dyn Fn(usize) + Sync) = &f;
        // SAFETY: `trait_obj` is a wide pointer (data, vtable). `&mut self` guarantees exclusive
        // access to `self.job`, and `WaitGuard` waits for every worker to finish and clears both
        // pointers before `execute` returns (even on unwind), so `f` outlives all worker calls.
        let (data, vtable): (*const (), *const ()) = unsafe { std::mem::transmute(trait_obj) };
        self.job.func.store(data as *mut (), Ordering::Relaxed);
        self.job.vtable.store(vtable as *mut (), Ordering::Relaxed);
        self.job.count.store(count, Ordering::Relaxed);
        self.job.done.store(0, Ordering::Relaxed);
        self.job.panicked.store(false, Ordering::Relaxed);

        let next_gen = self.job.generation.load(Ordering::Relaxed) + 1;
        self.job.generation.store(next_gen, Ordering::SeqCst);
        if self.job.parked.load(Ordering::SeqCst) > 0 {
            let mut parked_gen = self.job.park_lock.lock().expect("spin pool lock");
            *parked_gen = next_gen;
            self.job.park_cv.notify_all();
        }

        let target = self.workers - 1;
        struct WaitGuard<'a> {
            job: &'a Job,
            target: usize,
        }
        impl Drop for WaitGuard<'_> {
            fn drop(&mut self) {
                while self.job.done.load(Ordering::Acquire) < self.target {
                    std::hint::spin_loop();
                }
                self.job.func.store(std::ptr::null_mut(), Ordering::Relaxed);
                self.job
                    .vtable
                    .store(std::ptr::null_mut(), Ordering::Relaxed);
            }
        }
        let _guard = WaitGuard {
            job: &self.job,
            target,
        };

        // Calling thread executes its own stripe.
        let mut idx = 0;
        while idx < count {
            f(idx);
            idx += self.workers;
        }
        drop(_guard);
        if self.job.panicked.load(Ordering::Acquire) {
            panic!("spin pool worker panicked");
        }
    }
}

impl Drop for SpinPool {
    fn drop(&mut self) {
        self.job.shutdown.store(true, Ordering::Release);
        {
            let mut parked_gen = self.job.park_lock.lock().expect("spin pool lock");
            *parked_gen = parked_gen.wrapping_add(1);
            self.job.park_cv.notify_all();
        }
        for handle in self.handles.drain(..) {
            let _ = handle.join();
        }
    }
}

fn worker_loop(worker_id: usize, workers: usize, spin_limit: u32, job: &Job) {
    let mut seen_gen = 0_usize;
    loop {
        let mut spins = 0_u32;
        let current_gen = loop {
            let g = job.generation.load(Ordering::Acquire);
            if g != seen_gen {
                break g;
            }
            if job.shutdown.load(Ordering::Acquire) {
                return;
            }
            if spins < spin_limit {
                spins += 1;
                std::hint::spin_loop();
            } else {
                job.parked.fetch_add(1, Ordering::SeqCst);
                let mut parked_gen = job.park_lock.lock().expect("spin pool lock");
                while job.generation.load(Ordering::SeqCst) == seen_gen
                    && !job.shutdown.load(Ordering::Acquire)
                {
                    parked_gen = job.park_cv.wait(parked_gen).expect("spin pool condvar");
                }
                drop(parked_gen);
                job.parked.fetch_sub(1, Ordering::SeqCst);
                if job.shutdown.load(Ordering::Acquire) {
                    return;
                }
                let g = job.generation.load(Ordering::Acquire);
                if g != seen_gen {
                    break g;
                }
            }
        };
        seen_gen = current_gen;

        let count = job.count.load(Ordering::Relaxed);
        let data = job.func.load(Ordering::Relaxed) as *const ();
        let vtable = job.vtable.load(Ordering::Relaxed) as *const ();
        // SAFETY: `execute` takes `&mut self` (exclusive dispatch), populated `(data, vtable)` from
        // a live `&(dyn Fn(usize) + Sync)`, and waits until `done` reaches `workers - 1` before
        // returning.
        let func: &(dyn Fn(usize) + Sync) = unsafe { std::mem::transmute((data, vtable)) };

        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut idx = worker_id;
            while idx < count {
                func(idx);
                idx += workers;
            }
        }));
        if outcome.is_err() {
            job.panicked.store(true, Ordering::Release);
        }
        job.done.fetch_add(1, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::SpinPool;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    #[test]
    fn executes_every_index_across_generations() {
        let mut pool = SpinPool::new(4);
        for count in [0, 1, 2, 3, 4, 7, 16] {
            let hits: Vec<AtomicUsize> = (0..count).map(|_| AtomicUsize::new(0)).collect();
            pool.execute(count, |idx| {
                hits[idx].fetch_add(1, Ordering::Relaxed);
            });
            for (idx, hit) in hits.iter().enumerate() {
                assert_eq!(
                    hit.load(Ordering::Relaxed),
                    1,
                    "index {idx} for count {count}"
                );
            }
        }
    }

    #[test]
    fn wakes_cleanly_after_workers_park() {
        let mut pool = SpinPool::new(4);
        let sum = AtomicUsize::new(0);
        pool.execute(8, |idx| {
            sum.fetch_add(idx + 1, Ordering::Relaxed);
        });
        assert_eq!(sum.load(Ordering::Relaxed), 36);

        // Allow background workers to exhaust their spin budget and park on the condvar.
        std::thread::sleep(Duration::from_millis(20));

        let sum2 = AtomicUsize::new(0);
        pool.execute(8, |idx| {
            sum2.fetch_add(idx + 1, Ordering::Relaxed);
        });
        assert_eq!(sum2.load(Ordering::Relaxed), 36);
    }

    #[test]
    fn worker_panic_propagates_without_hanging() {
        let mut pool = SpinPool::new(4);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            pool.execute(4, |idx| {
                if idx == 1 {
                    panic!("deliberate worker panic");
                }
            });
        }));
        assert!(result.is_err(), "worker panic must propagate to caller");

        // Pool remains usable on subsequent generations after catching the worker panic.
        let sum = AtomicUsize::new(0);
        pool.execute(4, |idx| {
            sum.fetch_add(idx + 1, Ordering::Relaxed);
        });
        assert_eq!(sum.load(Ordering::Relaxed), 10);
    }
}
