//! Orderings that cross to and from a crate kept in Rust.

use ranks::Rank;
use std::cmp::Ordering;

fn name(order: Ordering) -> &'static str {
    match order {
        Ordering::Less => "less",
        Ordering::Equal => "equal",
        Ordering::Greater => "greater",
    }
}

fn compare(a: u32, b: u32) -> Ordering {
    Rank::new(a).against(&Rank::new(b))
}

fn allowed(rank: u32, limit: f64) -> bool {
    Rank::new(rank).within(limit) != Some(Ordering::Greater)
}

fn main() {
    for (a, b) in [(1, 2), (2, 2), (3, 2)] {
        let order = compare(a, b);
        println!("{a} {b}: {} {}", name(order), name(ranks::flipped(order)));
    }
    println!("{} {}", allowed(2, 2.5), allowed(3, 2.5));
    println!("{}", Rank::new(1).within(f64::NAN).is_none());
    let (all, count) = ranks::both(vec![compare(1, 1), compare(2, 1), compare(0, 1)]);
    println!("{} of {count}", name(all));
}
