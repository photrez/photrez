//! A bounded persistent worker pool for owned jobs, built on `std` only.
//!
//! Every job owns its input and returns its output, so the pool needs no
//! scoped-lifetime trick and no `unsafe`: callers move buffers in and get them
//! back. Workers are reused across calls, which removes the per-tile thread
//! spawn the stroke kernels paid on every pointer move.

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};

static GLOBAL_POOL: OnceLock<WorkerPool> = OnceLock::new();

/// Process-global worker pool shared across owned-job dispatches.
pub(crate) fn global_pool() -> &'static WorkerPool {
    GLOBAL_POOL.get_or_init(WorkerPool::bounded)
}

/// Upper bound on pool threads: more workers stop paying for their spawn.
const MAX_WORKERS: usize = 8;

/// The pool size used by the pixel kernels.
pub(crate) fn bounded_workers() -> usize {
    thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(1)
        .clamp(1, MAX_WORKERS)
}

type Job = Box<dyn FnOnce() + Send>;

/// Persistent worker threads fed by one shared job queue.
pub(crate) struct WorkerPool {
    sender: Option<Sender<Job>>,
    workers: Vec<JoinHandle<()>>,
}

impl WorkerPool {
    pub(crate) fn bounded() -> Self {
        Self::with_workers(bounded_workers())
    }

    pub(crate) fn with_workers(workers: usize) -> Self {
        let workers = workers.max(1);
        let (sender, receiver) = mpsc::channel::<Job>();
        let receiver = Arc::new(Mutex::new(receiver));
        let handles = (0..workers)
            .filter_map(|index| {
                let receiver = Arc::clone(&receiver);
                thread::Builder::new()
                    .name(format!("photrez-worker-{index}"))
                    .spawn(move || {
                        loop {
                            let next = match receiver.lock() {
                                Ok(queue) => queue.recv(),
                                Err(poisoned) => poisoned.into_inner().recv(),
                            };
                            match next {
                                Ok(job) => job(),
                                Err(_) => break,
                            }
                        }
                    })
                    .ok()
            })
            .collect();
        Self {
            sender: Some(sender),
            workers: handles,
        }
    }

    /// Run `work` over `items` on the pool and return the results in input
    /// order. A panicking job still frees its worker: the payload is re-raised
    /// on the caller after every other result is collected.
    pub(crate) fn map<T, R, F>(&self, items: Vec<T>, work: F) -> Vec<R>
    where
        T: Send + 'static,
        R: Send + 'static,
        F: Fn(T) -> R + Send + Sync + 'static,
    {
        let count = items.len();
        if count == 0 {
            return Vec::new();
        }
        let current = thread::current().id();
        if self
            .workers
            .iter()
            .any(|worker| worker.thread().id() == current)
        {
            let mut results = Vec::with_capacity(count);
            let mut first_panic: Option<Box<dyn Any + Send>> = None;
            for item in items {
                match catch_unwind(AssertUnwindSafe(|| work(item))) {
                    Ok(value) => results.push(value),
                    Err(payload) => {
                        if first_panic.is_none() {
                            first_panic = Some(payload);
                        }
                    }
                }
            }
            if let Some(payload) = first_panic {
                std::panic::resume_unwind(payload);
            }
            return results;
        }
        let work = Arc::new(work);
        let (result_sender, result_receiver) =
            mpsc::channel::<(usize, Result<R, Box<dyn Any + Send>>)>();
        for (index, item) in items.into_iter().enumerate() {
            let work = Arc::clone(&work);
            let result_sender = result_sender.clone();
            let job: Job = Box::new(move || {
                let outcome = catch_unwind(AssertUnwindSafe(|| work(item)));
                // The caller may have unwound already; a lost result is fine.
                let _ = result_sender.send((index, outcome));
            });
            match self.sender.as_ref() {
                Some(sender) if !self.workers.is_empty() => match sender.send(job) {
                    Ok(()) => {}
                    // The queue closed under us: run it here.
                    Err(returned) => (returned.0)(),
                },
                // No worker exists to run it.
                _ => job(),
            }
        }
        drop(result_sender);

        let mut results: Vec<Option<R>> = (0..count).map(|_| None).collect();
        let mut panic_payload = None;
        for (index, outcome) in result_receiver {
            match outcome {
                Ok(value) => {
                    if let Some(slot) = results.get_mut(index) {
                        *slot = Some(value);
                    }
                }
                Err(payload) => {
                    if panic_payload.is_none() {
                        panic_payload = Some(payload);
                    }
                }
            }
        }
        if let Some(payload) = panic_payload {
            std::panic::resume_unwind(payload);
        }
        let mut out = Vec::with_capacity(count);
        for (index, slot) in results.into_iter().enumerate() {
            match slot {
                Some(value) => out.push(value),
                // A worker died outside the guarded work: fail loudly instead
                // of silently dropping an item.
                None => {
                    std::panic::resume_unwind(Box::new(format!("worker pool lost job {index}")))
                }
            }
        }
        out
    }
}

impl Drop for WorkerPool {
    fn drop(&mut self) {
        // Closing the queue ends every worker's receive loop.
        self.sender.take();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

/// Split borrowed items across at most `workers` scoped threads and collect
/// their outputs in input order. For work that reads borrowed data, where an
/// owned-job pool cannot keep the borrow alive without `unsafe`.
pub(crate) fn scoped_map<'env, T, R, F>(items: &'env [T], workers: usize, work: F) -> Vec<R>
where
    T: Sync + 'env,
    R: Send + 'env,
    F: Fn(&'env T) -> R + Sync + 'env,
{
    if items.is_empty() {
        return Vec::new();
    }
    let workers = workers.min(items.len()).max(1);
    if workers == 1 {
        return items.iter().map(work).collect();
    }
    let chunk = items.len().div_ceil(workers);
    std::thread::scope(|scope| {
        let handles: Vec<_> = items
            .chunks(chunk)
            .map(|chunk| {
                let work = &work;
                scope.spawn(move || chunk.iter().map(work).collect::<Vec<R>>())
            })
            .collect();
        let mut out = Vec::with_capacity(items.len());
        for handle in handles {
            match handle.join() {
                Ok(chunk) => out.extend(chunk),
                Err(payload) => std::panic::resume_unwind(payload),
            }
        }
        out
    })
}

/// Below this many bytes one band is cheaper than a thread split.
const PARALLEL_ROWS_MIN_BYTES: usize = 64 * 1024;

/// Run `work` on disjoint row bands of `data` across the bounded worker count.
/// Each band gets its first absolute row and its own byte slice, so writes
/// never overlap; results return in row order.
pub fn map_row_bands<R, F>(data: &mut [u8], row_bytes: usize, work: F) -> Vec<R>
where
    R: Send,
    F: Fn(usize, &mut [u8]) -> R + Sync,
{
    if row_bytes == 0 || data.len() < row_bytes {
        return Vec::new();
    }
    let rows = data.len() / row_bytes;
    let workers = bounded_workers().min(rows).max(1);
    if workers == 1 || data.len() < PARALLEL_ROWS_MIN_BYTES {
        return vec![work(0, data)];
    }
    let band_rows = rows.div_ceil(workers);
    std::thread::scope(|scope| {
        let handles: Vec<_> = data
            .chunks_mut(band_rows * row_bytes)
            .enumerate()
            .map(|(index, band)| {
                let work = &work;
                let first_row = index * band_rows;
                scope.spawn(move || work(first_row, band))
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| match handle.join() {
                Ok(result) => result,
                Err(payload) => std::panic::resume_unwind(payload),
            })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_returns_results_in_input_order() {
        let pool = WorkerPool::with_workers(3);
        let squares = pool.map((0..64u32).collect(), |value| value * value);
        assert_eq!(
            squares,
            (0..64u32).map(|value| value * value).collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_panicking_job_re_raises_after_the_others_finish() {
        let pool = WorkerPool::with_workers(2);
        let payload = catch_unwind(AssertUnwindSafe(|| {
            let _: Vec<u32> = pool.map((0..8u32).collect(), |value| {
                assert_ne!(value, 5, "job 5 fails on purpose");
                value
            });
        }))
        .expect_err("the panic must reach the caller");
        let message = payload
            .downcast_ref::<String>()
            .cloned()
            .unwrap_or_default();
        assert!(message.contains("job 5 fails on purpose"), "{message}");
        // The pool survives a panicking batch: workers were released.
        assert_eq!(pool.map(vec![7u32, 8], |value| value + 1), vec![8, 9]);
    }

    #[test]
    fn an_empty_batch_touches_nothing() {
        let pool = WorkerPool::with_workers(1);
        let out: Vec<u32> = pool.map(Vec::new(), |value| value);
        assert!(out.is_empty());
    }

    #[test]
    fn global_pool_is_singleton_and_nested_map_runs_inline() {
        assert!(std::ptr::eq(global_pool(), global_pool()));
        let nested = global_pool().map(vec![1u32, 2, 3], |value| {
            global_pool().map(vec![value, value + 10], |inner| inner * 2)
        });
        assert_eq!(nested, vec![vec![2, 22], vec![4, 24], vec![6, 26]]);
    }

    #[test]
    fn map_row_bands_writes_disjoint_rows_and_keeps_row_order() {
        let row_bytes = 1024;
        let rows = 1024;
        let mut data = vec![0u8; row_bytes * rows];
        let starts = map_row_bands(&mut data, row_bytes, |first_row, band| {
            for row in band.chunks_mut(row_bytes) {
                row.fill((first_row % 251) as u8);
            }
            first_row
        });
        assert_eq!(starts.first(), Some(&0));
        assert!(starts.windows(2).all(|pair| pair[0] < pair[1]));
        for (index, start) in starts.iter().enumerate() {
            let end = starts.get(index + 1).copied().unwrap_or(rows);
            for row in *start..end {
                assert_eq!(
                    data[row * row_bytes],
                    (start % 251) as u8,
                    "row {row} belongs to the band starting at {start}"
                );
            }
        }
    }

    #[test]
    fn map_row_bands_runs_small_data_in_one_band() {
        let mut data = vec![0u8; 16];
        let starts = map_row_bands(&mut data, 4, |first_row, band| {
            band.fill((first_row + 1) as u8);
            first_row
        });
        assert_eq!(starts, vec![0]);
        assert!(data.iter().all(|byte| *byte == 1));
    }
}
