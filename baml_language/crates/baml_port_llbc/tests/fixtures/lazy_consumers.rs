//! The same consumers on iterators that are not over a list.

struct Countdown {
    left: usize,
    pulled: usize,
}

impl Iterator for Countdown {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        if self.left == 0 {
            return None;
        }
        self.left -= 1;
        self.pulled += 1;
        Some(self.left)
    }
}

fn countdown(left: usize) -> Countdown {
    Countdown { left, pulled: 0 }
}

fn total(xs: impl Iterator<Item = usize>) -> usize {
    xs.map(|x| x + 1).sum()
}

#[test]
fn consumes() {
    assert_eq!(countdown(5).count(), 5);
    assert_eq!(countdown(5).filter(|n| n % 2 == 0).count(), 3);
    assert_eq!(countdown(5).sum::<usize>(), 10);
    assert_eq!(
        (total(countdown(3)), total(vec![4, 5].into_iter())),
        (6, 11)
    );
    assert_eq!(countdown(9).map(|n| n * 2).nth(3), Some(10));
    assert_eq!(
        (countdown(2).nth(2), countdown(2).nth(usize::MAX)),
        (None, None)
    );
}

#[test]
fn pulls_up_to_the_item() {
    let mut source = countdown(10);
    assert_eq!(source.nth(2), Some(7));
    assert_eq!((source.pulled, source.next()), (3, Some(6)));
    assert_eq!(source.nth(0), Some(5));
}
