//! Persistent worker pool for disjoint renderer partitions.
//!
//! The software renderer contains many passes whose output elements are
//! mathematically independent but whose safe Rust types cannot express the
//! disjoint row/column ownership. This module centralizes the scheduling
//! primitive those passes use. Workers are long-lived so thread-local renderer
//! caches and worker identity survive across frames; every dispatch is still
//! a barrier, preserving the exact pass ordering of the serial renderer.

use std::any::Any;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

type ErasedJob = Arc<dyn Fn(usize) + Send + Sync + 'static>;

struct SharedState {
    generation: u64,
    active_workers: usize,
    remaining: usize,
    job: Option<ErasedJob>,
    panic_entries: Vec<Box<dyn Any + Send>>,
}

struct Shared {
    state: Mutex<SharedState>,
    job_available: Condvar,
    job_done: Condvar,
}

struct Pool {
    shared: Arc<Shared>,
    /// Serializes complete dispatch barriers. Rust test harnesses and other
    /// hosts may invoke independent render operations concurrently; the pool
    /// itself has one job slot, so those callers must queue rather than race
    /// generations. Renderer passes within one frame never nest dispatches.
    batch: Mutex<()>,
    workers: usize,
}

static POOL: OnceLock<Pool> = OnceLock::new();

/// Lifetime erasure for a scoped job. This is sound at the use site because
/// `Pool::run` blocks until every worker has finished the job before the
/// borrowed closure environment can be dropped. The payload itself is never
/// stored beyond that completion barrier.
unsafe fn erase_job_lifetime<'a>(
    job: Box<dyn Fn(usize) + Send + Sync + 'a>,
) -> Box<dyn Fn(usize) + Send + Sync + 'static> {
    std::mem::transmute(job)
}

fn finish_one(shared: &Shared, result: std::thread::Result<()>) {
    let mut state = shared.state.lock().unwrap();
    if let Err(payload) = result {
        // Retain every payload until the completion barrier rather than
        // dropping later payloads inside the state mutex. `panic_any` values
        // may have user-defined destructors; running one with this guard live
        // could poison the pool while borrowed scoped jobs are still active.
        state.panic_entries.push(payload);
    }
    state.remaining = state.remaining.saturating_sub(1);
    if state.remaining == 0 {
        shared.job_done.notify_all();
    }
}

fn worker_main(shared: Arc<Shared>, index: usize) {
    let mut completed_generation = 0u64;
    loop {
        let (generation, active_workers, job) = {
            let mut state = shared.state.lock().unwrap();
            loop {
                if state.job.is_some() && state.generation != completed_generation {
                    break;
                }
                state = shared.job_available.wait(state).unwrap();
            }
            // Do not clone the erased job for inactive workers. Every active
            // clone is explicitly dropped before its completion is counted,
            // so no type-erased reference-bearing closure can outlive the
            // dispatch barrier even if a worker thread is descheduled.
            (
                state.generation,
                state.active_workers,
                if index < state.active_workers {
                    state.job.as_ref().map(Arc::clone)
                } else {
                    None
                },
            )
        };
        if index < active_workers {
            let job = job.expect("active worker dispatch includes the shared job");
            let result = catch_unwind(AssertUnwindSafe(|| job(index)));
            drop(job);
            finish_one(&shared, result);
        }
        completed_generation = generation;
    }
}

impl Pool {
    fn create() -> Self {
        let workers = std::thread::available_parallelism()
            .map(|count| count.get())
            .unwrap_or(1)
            .max(1);
        let shared = Arc::new(Shared {
            state: Mutex::new(SharedState {
                generation: 0,
                active_workers: 0,
                remaining: 0,
                job: None,
                panic_entries: Vec::new(),
            }),
            job_available: Condvar::new(),
            job_done: Condvar::new(),
        });
        // Worker zero is the calling render thread. Background workers carry
        // indices 1..workers, keeping the total compute width equal to the
        // old scoped-thread implementation without spawning an extra sleeper.
        for index in 1..workers {
            let worker_shared = shared.clone();
            std::thread::Builder::new()
                .name(format!("cg-render-worker-{index}"))
                .spawn(move || worker_main(worker_shared, index))
                .expect("spawn cg-render persistent worker");
        }
        Pool {
            shared,
            batch: Mutex::new(()),
            workers,
        }
    }

    fn workers(&self) -> usize {
        self.workers
    }

    /// Run `job` once for worker indices `0..workers` and block until all
    /// invocations finish. The closure may borrow stack state; the completion
    /// barrier in this function is what makes the internal type erasure safe.
    fn run<G>(&self, workers: usize, job: G)
    where
        G: Fn(usize) + Sync,
    {
        debug_assert!(workers >= 1);
        debug_assert!(workers <= self.workers);
        if workers == 1 {
            job(0);
            return;
        }

        let _batch = self.batch.lock().unwrap();
        let job_ref = &job;
        let scoped: Box<dyn Fn(usize) + Send + Sync + '_> = Box::new(move |worker| {
            job_ref(worker);
        });
        // SAFETY: the erased job is removed and no worker references it after
        // the completion barrier below. `remaining` cannot reach zero until
        // every selected worker has returned from its invocation.
        let erased = unsafe { erase_job_lifetime(scoped) };
        let erased: ErasedJob = erased.into();

        {
            let mut state = self.shared.state.lock().unwrap();
            state.generation = state.generation.wrapping_add(1);
            state.active_workers = workers;
            state.remaining = workers;
            // The previous batch is completed before its batch mutex is
            // released, so all of its payloads have already been moved out.
            debug_assert!(state.panic_entries.is_empty());
            state.job = Some(erased);
            self.shared.job_available.notify_all();
        }

        let main_result = catch_unwind(AssertUnwindSafe(|| job(0)));
        finish_one(&self.shared, main_result);

        let mut panic_entries = {
            let mut state = self.shared.state.lock().unwrap();
            while state.remaining != 0 {
                state = self.shared.job_done.wait(state).unwrap();
            }
            state.job = None;
            std::mem::take(&mut state.panic_entries)
        };
        // Finish the serialized batch before propagating a worker panic.
        // Dropping the guard during ordinary control flow keeps the batch
        // mutex unpoisoned; poisoning it here would make every subsequent
        // independent render invocation fail even though the worker-pool
        // state itself was already restored to its idle invariant above.
        drop(_batch);
        let panic = if panic_entries.is_empty() {
            None
        } else {
            let first = panic_entries.remove(0);
            // Only one panic can be propagated. Any additional payloads are
            // dropped strictly after the job-completion barrier and after the
            // batch/state guards have been released.
            drop(panic_entries);
            Some(first)
        };
        if let Some(payload) = panic {
            resume_unwind(payload);
        }
    }
}

fn pool() -> &'static Pool {
    POOL.get_or_init(Pool::create)
}

/// Number of persistent compute workers, including the calling render thread
/// as worker zero.
pub fn worker_count() -> usize {
    pool().workers()
}

/// Execute an index-space partition whose elements are mathematically
/// disjoint. Striding the partition keeps adjacent screen columns/rows (with
/// their smoothly varying costs) spread across workers. Every element is
/// computed exactly once and no element reads another element's output, so
/// scheduling cannot affect the framebuffer result.
pub fn parallel_independent<F>(extent: usize, parallel: bool, work: F)
where
    F: Fn(usize) + Sync,
{
    parallel_independent_chunked(extent, parallel, 1, work);
}

/// Chunked variant of the disjoint index-space partition. Workers receive
/// contiguous runs of `chunk` indices strided by `workers * chunk`, keeping
/// screen-adjacent columns on the same worker for cache locality while
/// round-robin chunks still spread smoothly varying costs across workers.
pub fn parallel_independent_chunked<F>(extent: usize, parallel: bool, chunk: usize, work: F)
where
    F: Fn(usize) + Sync,
{
    parallel_independent_chunked_inner(extent, parallel, chunk, 32, work);
}

/// Heavy-element variant without the small-extent serial threshold.
///
/// The sole production consumer is the object scanline-band pass. That pass
/// presently reconstructs a mutable framebuffer handle independently inside
/// every band closure. Even when scanline clipping makes the byte ranges
/// disjoint, simultaneous live `&mut Frame` values are invalid under Rust's
/// aliasing rules; correctness cannot be recovered by documentation. Since
/// the owning compositor is outside this crate, keep this compatibility entry
/// point serial until it is replaced by an ownership-safe row-band partition.
/// The serial fallback still invokes every band exactly once and therefore
/// preserves rendered output and ordering.
pub fn parallel_independent_heavy<F>(extent: usize, parallel: bool, work: F)
where
    F: Fn(usize) + Sync,
{
    let _ = parallel;
    parallel_independent_chunked_inner(extent, false, 1, 1, work);
}

fn parallel_independent_chunked_inner<F>(
    extent: usize,
    parallel: bool,
    chunk: usize,
    serial_threshold: usize,
    work: F,
)
where
    F: Fn(usize) + Sync,
{
    let workers = pool().workers().min(extent);
    if !parallel || workers <= 1 || extent < serial_threshold {
        for index in 0..extent {
            work(index);
        }
        return;
    }
    let chunk = chunk.max(1);
    let chunk_count = extent.div_ceil(chunk);
    let work = &work;
    pool().run(workers, move |worker| {
        let mut chunk_index = worker;
        while chunk_index < chunk_count {
            let start = chunk_index * chunk;
            let end = (start + chunk).min(extent);
            for index in start..end {
                work(index);
            }
            chunk_index += workers;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn chunked_partition_covers_every_index_exactly_once() {
        for (extent, chunk) in [(1usize, 1usize), (17, 3), (64, 16), (103, 7)] {
            let counts = (0..extent).map(|_| AtomicUsize::new(0)).collect::<Vec<_>>();
            parallel_independent_chunked(extent, true, chunk, |index| {
                counts[index].fetch_add(1, Ordering::Relaxed);
            });
            for (index, count) in counts.iter().enumerate() {
                assert_eq!(
                    count.load(Ordering::Relaxed),
                    1,
                    "index {index} of extent {extent} chunk {chunk}"
                );
            }
        }
    }

    #[test]
    fn worker_panic_does_not_poison_later_batches() {
        let panicked = std::panic::catch_unwind(|| {
            parallel_independent(8, true, |index| {
                if index == 3 {
                    panic!("intentional worker-pool panic test");
                }
            });
        });
        assert!(panicked.is_err(), "worker panic must propagate to the caller");

        // The job slot is cleared before propagation and the batch guard is
        // dropped first, so a later independent batch must still execute.
        let ran = AtomicUsize::new(0);
        parallel_independent(8, true, |_| {
            ran.fetch_add(1, Ordering::Relaxed);
        });
        assert_eq!(ran.load(Ordering::Relaxed), 8);
    }

    #[test]
    fn multiple_worker_panics_are_retained_until_after_the_barrier() {
        struct Payload {
            dropped: &'static AtomicUsize,
        }
        impl Drop for Payload {
            fn drop(&mut self) {
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
        static DROPPED: AtomicUsize = AtomicUsize::new(0);
        DROPPED.store(0, Ordering::Relaxed);
        if worker_count() < 2 {
            return;
        }

        let panicked = std::panic::catch_unwind(|| {
            // Indices zero and one are owned by distinct workers for every
            // multi-worker width; choosing same-lane indices would consume the
            // first panic before the second index ever ran. One caller-visible
            // panic still wins even though both lanes execute.
            parallel_independent(64, true, |index| {
                if index == 0 || index == 1 {
                    std::panic::panic_any(Payload { dropped: &DROPPED });
                }
            });
        });
        assert!(panicked.is_err());
        // The non-propagated payload is dropped immediately after the pool
        // barrier; the propagated payload remains inside the Err result.
        assert_eq!(DROPPED.load(Ordering::Relaxed), 1);
        drop(panicked);
        assert_eq!(DROPPED.load(Ordering::Relaxed), 2);

        let ran = AtomicUsize::new(0);
        parallel_independent(64, true, |_| {
            ran.fetch_add(1, Ordering::Relaxed);
        });
        assert_eq!(ran.load(Ordering::Relaxed), 64);
    }

    #[test]
    fn concurrent_callers_are_serialized_and_all_work_completes() {
        static COMPLETED: AtomicUsize = AtomicUsize::new(0);
        COMPLETED.store(0, Ordering::Relaxed);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    parallel_independent(64, true, |_| {
                        COMPLETED.fetch_add(1, Ordering::Relaxed);
                    });
                });
            }
        });
        assert_eq!(COMPLETED.load(Ordering::Relaxed), 4 * 64);
    }

    #[test]
    fn scoped_closure_environment_survives_until_barrier() {
        // Compile-time/lifetime regression for the scoped-job contract: the
        // closure borrows host-stack state across worker invocations and the
        // dispatcher must not return before every use is complete.
        let mut values = vec![0usize; 96];
        let completed = AtomicUsize::new(0);
        parallel_independent(values.len(), true, |index| {
            completed.fetch_add(1, Ordering::Relaxed);
            // The values slice cannot be written through a shared Fn closure
            // in safe Rust; touching its length here is deliberately a read-only
            // borrow of the scoped environment.
            assert!(index < values.len());
        });
        assert_eq!(completed.load(Ordering::Relaxed), values.len());
        values.fill(1);
        assert!(values.iter().all(|&value| value == 1));
    }
}
