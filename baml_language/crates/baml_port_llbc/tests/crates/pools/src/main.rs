//! Pools as `globset` and `ignore` use them.

use regex_automata::util::pool::{Pool, PoolGuard};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

type Make =
    Box<dyn Fn() -> Vec<bool> + Send + Sync + std::panic::UnwindSafe + std::panic::RefUnwindSafe>;

#[derive(Clone)]
struct Set {
    lens: Vec<usize>,
    matches: Arc<Pool<Vec<usize>>>,
    seen: Option<Arc<Pool<Vec<bool>, Make>>>,
}

impl Set {
    fn new(lens: &[usize]) -> Set {
        let count = lens.len();
        let make: Make = Box::new(move || vec![false; count]);
        Set {
            lens: lens.to_vec(),
            matches: Arc::new(Pool::with_available_parallelism_capacity(|| vec![])),
            seen: Some(Arc::new(Pool::new(make))),
        }
    }

    fn of_len(&self, len: usize, into: &mut Vec<usize>) {
        into.clear();
        for (i, l) in self.lens.iter().enumerate() {
            if *l == len {
                into.push(i);
            }
        }
    }

    fn last(&self, text: &str) -> Option<usize> {
        let mut matches = self.matches.get();
        self.of_len(text.len(), &mut matches);
        for &i in matches.iter().rev() {
            if i != 3 {
                return Some(i);
            }
        }
        None
    }

    fn marked(&self, text: &str) -> String {
        let Some(pool) = &self.seen else {
            return String::new();
        };
        let mut seen = pool.get();
        for s in seen.iter_mut() {
            *s = false;
        }
        let mut found = vec![];
        self.of_len(text.len(), &mut found);
        for i in found {
            seen[i] = true;
        }
        let out = seen.iter().map(|s| if *s { 'x' } else { '.' }).collect();
        PoolGuard::put(seen);
        out
    }
}

/// A pool makes a value only when none is free.
fn reuses() {
    let made = Arc::new(AtomicUsize::new(0));
    let pool = {
        let made = Arc::clone(&made);
        Pool::new(move || {
            made.fetch_add(1, Ordering::SeqCst);
            vec![0u8; 2]
        })
    };
    for n in 0..5 {
        let mut value = pool.get();
        value[0] = n;
        if n % 2 == 0 {
            PoolGuard::put(value);
        }
    }
    println!("{:?} of {}", *pool.get(), made.load(Ordering::SeqCst));
}

fn main() {
    reuses();
    let set = Set::new(&[1, 2, 1, 2]);
    let other = set.clone();
    for text in ["a", "bb", "ccc"] {
        println!("{:?} {}", set.last(text), other.marked(text));
    }
}
