//! A function over any kind of range, which only a copy can read.
use std::ops::{Bound, RangeBounds};

fn bounds(range: impl RangeBounds<usize>) -> (usize, Option<usize>) {
    let start = match range.start_bound() {
        Bound::Included(&i) => i,
        Bound::Excluded(&i) => i + 1,
        Bound::Unbounded => 0,
    };
    let end = match range.end_bound() {
        Bound::Included(&i) => Some(i + 1),
        Bound::Excluded(&i) => Some(i),
        Bound::Unbounded => None,
    };
    (start, end)
}

pub fn check() {
    assert_eq!(bounds(2..5), (2, Some(5)));
    assert_eq!(bounds(2..=5), (2, Some(6)));
    assert_eq!(bounds(..), (0, None));
    assert_eq!(bounds(..4), (0, Some(4)));
    assert_eq!(bounds(..=4), (0, Some(5)));
    let kept = 1..3;
    assert_eq!(bounds(kept), (1, Some(3)));
}
