//! Work that reads the crate and writes nothing, done on many threads.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Fewer items than this are not worth a context for each thread.
const WORTH_THREADS: usize = 256;

/// What `f` gives for each of `items`, in their order. A context can't be
/// shared, so each thread works with one of its own that `fresh` makes, and
/// the caller's `own` serves when there is too little to share out.
pub(crate) fn map<C, T: Sync, R: Send>(
    items: &[T],
    own: &C,
    fresh: &(dyn Fn() -> C + Sync),
    f: &(dyn Fn(&C, &T) -> R + Sync),
) -> Vec<R> {
    if items.len() < WORTH_THREADS {
        return items.iter().map(|item| f(own, item)).collect();
    }
    let next = AtomicUsize::new(0);
    let found: Mutex<Vec<(usize, R)>> = Mutex::new(Vec::with_capacity(items.len()));
    rayon::scope(|s| {
        for _ in 0..rayon::current_num_threads() {
            s.spawn(|_| {
                let cx = fresh();
                let mut mine = vec![];
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(i) else {
                        break;
                    };
                    mine.push((i, f(&cx, item)));
                }
                let mut found = found
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                found.append(&mut mine);
            });
        }
    });
    let mut found = found
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    found.sort_unstable_by_key(|(i, _)| *i);
    found.into_iter().map(|(_, r)| r).collect()
}
