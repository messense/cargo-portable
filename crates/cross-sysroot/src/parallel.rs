//! Bounded, order-preserving scoped worker pool for sysroot and archive builds.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Result;

pub(crate) fn parallelism() -> usize {
    std::thread::available_parallelism().map_or(4, usize::from)
}

/// Apply `f` to `items` across at most `parallelism()` worker threads while
/// returning results in deterministic input order.
///
/// Workers stop pulling new items after the first error. All spawned threads
/// are joined before returning so panics propagate via `resume_unwind`.
pub(crate) fn try_map<I, T, F>(items: Vec<I>, f: F) -> Result<Vec<T>>
where
    I: Send,
    T: Send,
    F: Fn(I) -> Result<T> + Sync,
{
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let workers = parallelism().min(items.len());
    if workers <= 1 {
        return items.into_iter().map(f).collect();
    }
    let mut slots: Vec<Option<T>> = (0..items.len()).map(|_| None).collect();
    let queue = Mutex::new(items.into_iter().zip(slots.iter_mut()));
    let failed = AtomicBool::new(false);
    let f = &f;
    let queue_ref = &queue;
    let failed_ref = &failed;
    std::thread::scope(|s| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                s.spawn(move || -> Result<()> {
                    while !failed_ref.load(Ordering::Relaxed) {
                        let Some((item, slot)) = queue_ref.lock().unwrap().next() else {
                            break;
                        };
                        match f(item) {
                            Ok(value) => *slot = Some(value),
                            Err(err) => {
                                failed_ref.store(true, Ordering::Relaxed);
                                return Err(err);
                            }
                        }
                    }
                    Ok(())
                })
            })
            .collect();
        // Join even after an error so the scope doesn't discard a later panic payload.
        let mut result = Ok(());
        for handle in handles {
            let outcome = handle
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
            result = result.and(outcome);
        }
        result
    })?;
    Ok(slots.into_iter().map(|slot| slot.unwrap()).collect())
}
