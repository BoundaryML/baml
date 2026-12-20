//! Work that reads the crate and writes nothing, done on many threads.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Fewer items than this are not worth a context for each thread.
const WORTH_THREADS: usize = 256;

/// The contexts that threads worked with, which the next work takes up
/// with what they have found for themselves.
pub(crate) struct Contexts<'f, C> {
    fresh: &'f (dyn Fn() -> C + Sync),
    idle: Mutex<Vec<C>>,
}

impl<'f, C> Contexts<'f, C> {
    /// None yet: `fresh` makes one when a thread has none to take.
    pub(crate) fn new(fresh: &'f (dyn Fn() -> C + Sync)) -> Self {
        Contexts {
            fresh,
            idle: Mutex::new(vec![]),
        }
    }

    fn idle(&self) -> std::sync::MutexGuard<'_, Vec<C>> {
        self.idle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// What `f` gives for each of `items`, in their order. A context can't be
/// shared, so each thread works with one of `contexts`, and the caller's
/// `own` serves when there is too little to share out. What `f` gives must
/// not depend on what a context was used for before.
pub(crate) fn map<C: Send, T: Sync, R: Send>(
    items: &[T],
    own: &C,
    contexts: &Contexts<C>,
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
                let taken = contexts.idle().pop();
                let cx = taken.unwrap_or_else(contexts.fresh);
                let mut mine = vec![];
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(i) else {
                        break;
                    };
                    mine.push((i, f(&cx, item)));
                }
                contexts.idle().push(cx);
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
