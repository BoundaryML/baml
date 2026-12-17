use std::collections::BTreeSet;
use std::iter::FromIterator;

#[derive(Clone)]
struct Word {
    text: String,
    len: usize,
}

fn lengths(words: &[&str]) -> Vec<usize> {
    words.iter().map(|w| w.len()).collect()
}

fn owned(words: &[Word]) -> Vec<Word> {
    words.iter().cloned().collect()
}

// The adapter arrives as a value, so collecting walks its representation.
fn gather<I: Iterator<Item = String>>(items: I) -> Vec<String> {
    items.collect()
}

fn first_rest(words: Vec<String>) -> (Option<String>, usize) {
    let mut it = words.into_iter();
    let first = it.next();
    if it.next().is_none() {
        return (first, 100);
    }
    let rest = it.as_slice().len();
    (first, rest)
}

fn trigrams(text: &str) -> BTreeSet<Vec<u8>> {
    let grams: Vec<Vec<u8>> = text.as_bytes().windows(3).map(|w| w.to_vec()).collect();
    BTreeSet::from_iter(grams)
}

fn similarity(a: &str, b: &str) -> (usize, usize) {
    let (x, y) = (trigrams(a), trigrams(b));
    (x.union(&y).count(), x.intersection(&y).count())
}

pub fn describe(words: &[&str]) -> String {
    let mut total = 0;
    for &w in words.iter() {
        total += w.len();
    }
    let mut seen = BTreeSet::new();
    let mut duplicates = 0;
    for &w in words.iter() {
        if !seen.insert(w) {
            duplicates += 1;
        }
    }
    let structs: Vec<Word> = words
        .iter()
        .map(|w| Word {
            text: w.to_string(),
            len: w.len(),
        })
        .collect();
    let mut copies = owned(&structs);
    copies[0].len = 99;
    let names = gather(words.iter().map(|w| w.to_string()));
    let converted = gather(words.to_vec().into_iter().map(Into::into));
    let (first, rest) = first_rest(names);
    let alphabetic = words
        .iter()
        .all(|w| w.chars().all(|c| c.is_ascii_alphabetic()));
    let (union, common) = similarity(words[0], words[1]);
    format!(
        "{} {} {} {} {} {} {} {} {} {} {}",
        total,
        lengths(words).len(),
        duplicates,
        structs[0].len,
        copies[0].text,
        converted.len(),
        first.unwrap_or_default(),
        rest,
        alphabetic,
        union,
        common
    )
}

struct Queue {
    items: Vec<u32>,
}

impl Queue {
    fn first(&self) -> Option<u32> {
        self.items.iter().next().copied()
    }
}

fn head(xs: &[String]) -> Option<&String> {
    xs.iter().next()
}

#[test]
fn a_first_item_stays_in_its_list() {
    let q = Queue { items: vec![4, 5] };
    assert_eq!((q.first(), q.first(), q.items.len()), (Some(4), Some(4), 2));
    let xs = vec!["a".to_string(), "b".to_string()];
    assert_eq!(head(&xs).unwrap(), "a");
    let first = xs.iter().next();
    assert_eq!(first, head(&xs));
    let mut it = xs.iter();
    assert_eq!((it.next(), it.next(), it.next()), (xs.first(), xs.last(), None));
    assert_eq!(xs.len(), 2);
}

#[test]
fn walks_owned_and_borrowed_iterators() {
    assert_eq!(
        describe(&["search", "searcher", "search", "x1"]),
        "22 4 1 6 search 4 search 2 false 6 4".to_string()
    );
    assert_eq!(
        describe(&["abc", "abd"]),
        "6 2 0 3 abc 2 abc 0 true 2 0".to_string()
    );
}

/// Like `walkdir::DirList`.
enum Listed {
    Open { at: u32, upto: u32 },
    Closed(std::vec::IntoIter<u32>),
}

impl Listed {
    fn close(&mut self) {
        if let Listed::Open { .. } = *self {
            *self = Listed::Closed(self.collect::<Vec<_>>().into_iter());
        }
    }
}

impl Iterator for Listed {
    type Item = u32;

    fn next(&mut self) -> Option<u32> {
        match *self {
            Listed::Closed(ref mut it) => it.next(),
            Listed::Open { ref mut at, upto } => {
                if *at == upto {
                    return None;
                }
                *at += 1;
                Some(*at)
            }
        }
    }
}

#[test]
fn enums_that_iterate() {
    let mut listed = Listed::Open { at: 0, upto: 4 };
    assert_eq!(listed.next(), Some(1));
    listed.close();
    assert!(matches!(listed, Listed::Closed(_)));
    assert_eq!(listed.next(), Some(2));
    let mut rest: Vec<_> = listed.collect();
    rest.sort_by(|a, b| b.cmp(a));
    assert_eq!(rest, [4, 3]);
    let mut lists = vec![Listed::Closed(rest.into_iter())];
    let next = lists.last_mut().expect("a list").next();
    assert_eq!(next, Some(4));
    assert_eq!(lists.pop().unwrap().collect::<Vec<_>>(), [3]);
}

fn total<I: IntoIterator<Item = u32>>(items: I) -> u32 {
    items.into_iter().sum()
}

#[test]
fn options_as_iterators() {
    assert_eq!((total(None), total(Some(4)), total(vec![1, 2])), (0, 4, 3));
}

struct Steps {
    sizes: [u8; 4],
    len: usize,
}

impl<'a> IntoIterator for &'a Steps {
    type IntoIter = std::slice::Iter<'a, u8>;
    type Item = &'a u8;

    fn into_iter(self) -> Self::IntoIter {
        self.sizes[..self.len].iter()
    }
}

impl Steps {
    fn fits(&self, sizes: &[u8]) -> bool {
        for (&size, most) in sizes.iter().zip(self) {
            if size > *most {
                return false;
            }
        }
        true
    }
}

fn joined<I: IntoIterator<Item = String>>(parts: I) -> String {
    parts.into_iter().map(|p| p + ".").collect()
}

#[test]
fn std_calls_use_the_crates_iterators() {
    let steps = Steps { sizes: [3, 2, 1, 0], len: 2 };
    assert!(steps.fits(&[3, 1, 9]));
    assert!(!steps.fits(&[3, 3]));
    let mut all = vec![7];
    all.extend(&steps);
    assert_eq!(all, [7, 3, 2]);
    assert_eq!(joined(vec![]), "");
    assert_eq!(joined(Some("a".to_owned())), "a.");
}

/// Loops over ranges that BAML has no `for` for.
fn first_pair(ends: &[usize], wanted: usize) -> Result<(usize, usize), String> {
    for i in 0..ends.len() {
        let end = ends[i];
        if end > 100 {
            return Err("too long".to_string());
        }
        for j in 0..end {
            if i + j == wanted {
                return Ok((i, j));
            }
            if j > 50 {
                return Err(format!("{i}: {j}"));
            }
        }
    }
    Ok((0, 0))
}

#[test]
fn nested_ranges() {
    assert_eq!(first_pair(&[2, 5], 4), Ok((1, 3)));
    assert_eq!(first_pair(&[2, 101], 9), Err("too long".to_string()));
    assert_eq!(first_pair(&[2, 60], 90), Err("1: 51".to_string()));
    assert_eq!(first_pair(&[], 1), Ok((0, 0)));
}
