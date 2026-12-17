use std::num::NonZeroUsize;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct NonMaxUsize(NonZeroUsize);

impl NonMaxUsize {
    fn new(value: usize) -> Option<NonMaxUsize> {
        NonZeroUsize::new(value.wrapping_add(1)).map(NonMaxUsize)
    }

    fn get(self) -> usize {
        self.0.get().wrapping_sub(1)
    }
}

fn slots(n: usize) -> usize {
    let a = NonMaxUsize::new(n).unwrap();
    let b = NonMaxUsize::new(n + 1).unwrap();
    let max = NonMaxUsize::new(usize::MAX).is_none() as usize;
    let small = (200u8.wrapping_add(100)) as usize;
    let order = (a < b) as usize + (a == a) as usize;
    a.get() * 1000 + b.get() + max * 10 + small + order * 100000
}

#[test]
fn stores_offsets_as_nonzero() {
    assert_eq!(slots(4), 4000 + 5 + 10 + 44 + 200000);
    assert_eq!(slots(0), 1 + 10 + 44 + 200000);
}
