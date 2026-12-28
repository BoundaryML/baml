//! A crate kept in Rust whose functions take and give orderings.

use std::cmp::Ordering;

pub struct Rank(u32);

impl Rank {
    pub fn new(rank: u32) -> Rank {
        Rank(rank)
    }

    pub fn against(&self, other: &Rank) -> Ordering {
        self.0.cmp(&other.0)
    }

    /// Like `log`'s `PartialOrd<LevelFilter> for Level`, which each of its
    /// macros calls.
    pub fn within(&self, limit: f64) -> Option<Ordering> {
        f64::from(self.0).partial_cmp(&limit)
    }
}

pub fn flipped(order: Ordering) -> Ordering {
    order.reverse()
}

pub fn both(orders: Vec<Ordering>) -> (Ordering, usize) {
    let all = orders.iter().fold(Ordering::Equal, |all, order| all.then(*order));
    (all, orders.len())
}
