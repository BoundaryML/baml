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
