//! A generic iterator that numbers the items of another, as the one over the
//! states of an automaton does.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Id(u32);

struct Ids {
    at: u32,
    end: u32,
}

impl Iterator for Ids {
    type Item = Id;
    fn next(&mut self) -> Option<Id> {
        if self.at >= self.end {
            return None;
        }
        self.at += 1;
        Some(Id(self.at - 1))
    }
}

struct WithIds<I> {
    it: I,
    ids: Ids,
}

impl<I: Iterator + ExactSizeIterator> WithIds<I> {
    fn new(it: I) -> WithIds<I> {
        let end = it.len() as u32;
        WithIds { it, ids: Ids { at: 0, end } }
    }
}

impl<I: Iterator + ExactSizeIterator> Iterator for WithIds<I> {
    type Item = (Id, I::Item);
    fn next(&mut self) -> Option<(Id, I::Item)> {
        let item = self.it.next()?;
        let id = self.ids.next().unwrap();
        Some((id, item))
    }
}

struct Twice<I> {
    it: I,
}

impl<I: Iterator> Iterator for Twice<I>
where
    I::Item: Copy,
{
    type Item = (I::Item, I::Item);
    fn next(&mut self) -> Option<Self::Item> {
        let item = self.it.next()?;
        Some((item, item))
    }
}

struct Doubled<I> {
    it: I,
}

impl<I: Iterator<Item = usize>> Iterator for Doubled<I> {
    type Item = usize;
    fn next(&mut self) -> Option<usize> {
        self.it.next().map(|n| n * 2)
    }
}

trait Numbered: Iterator {
    fn doubled(self) -> Doubled<Self>
    where
        Self: Sized,
    {
        Doubled { it: self }
    }

    fn twice(self) -> Twice<Self>
    where
        Self: Sized,
    {
        Twice { it: self }
    }

    fn with_ids(self) -> WithIds<Self>
    where
        Self: Sized + ExactSizeIterator,
    {
        WithIds::new(self)
    }
}

impl<I: Iterator> Numbered for I {}

/// Moves each span by twice its place in the list.
fn shift_all(spans: &mut Vec<(u32, u32)>) -> Result<(), String> {
    for (id, &mut (ref mut start, ref mut end)) in spans.iter_mut().with_ids() {
        let by = id.0 as u32 * 2;
        *end = end.checked_add(by).ok_or_else(|| format!("{end} is too much"))?;
        if *start == 7 {
            continue;
        }
        *start += by;
    }
    Ok(())
}

pub fn check() {
    let names = vec!["a".to_string(), "b".to_string()];
    let mut seen = vec![];
    for (id, name) in names.iter().with_ids() {
        seen.push(format!("{}{}", name, id.0));
    }
    assert_eq!(seen, ["a0", "b1"]);
    let last = names.iter().with_ids().last().unwrap();
    assert_eq!((last.0, last.1.as_str()), (Id(1), "b"));
    assert_eq!(names.len(), 2);
    let sizes = [3usize, 4];
    let sum: usize = sizes.iter().with_ids().map(|(id, n)| id.0 as usize * n).sum();
    assert_eq!(sum, 4);
    let twice: Vec<(usize, usize)> = sizes.iter().copied().twice().collect();
    assert_eq!(twice, [(3, 3), (4, 4)]);
    let doubled: Vec<usize> = sizes.iter().copied().doubled().collect();
    assert_eq!(doubled, [6, 8]);
    let nested: Vec<(usize, usize)> = sizes.iter().map(|n| n + 1).doubled().twice().collect();
    assert_eq!(nested, [(8, 8), (10, 10)]);
    let lens = names.iter().map(|n| n.len() + 1);
    let both: Vec<(u32, &str, usize)> =
        names.iter().with_ids().zip(lens).map(|((id, n), len)| (id.0, n.as_str(), len)).collect();
    assert_eq!(both, [(0, "a", 2), (1, "b", 2)]);
    let mut firsts = vec![];
    for ((id, n), m) in sizes.iter().with_ids().zip(vec![7u8]) {
        firsts.push((id.0, *n, m));
    }
    assert_eq!(firsts, [(0, 3, 7)]);
    let mut spans = vec![(0, 1), (7, 8), (2, 3)];
    assert_eq!(shift_all(&mut spans), Ok(()));
    assert_eq!(spans, [(0, 1), (7, 10), (6, 7)]);
    let mut spans = vec![(0, 1), (1, 2), (2, u32::MAX), (3, 4)];
    assert!(shift_all(&mut spans).is_err());
    assert_eq!(spans, [(0, 1), (3, 4), (2, u32::MAX), (3, 4)]);
    let mut counts = vec![1u8, 2, 3];
    for (id, n) in counts[1..].iter_mut().with_ids() {
        *n += id.0 as u8 + 1;
    }
    assert_eq!(counts, [1, 3, 5]);
}
