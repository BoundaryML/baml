//! Iterators that are not over a list: elements come only as asked for.

use std::cmp::Ordering;
use std::path::Path;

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

fn maybe_reversed<'a, I>(items: I, reversed: bool) -> Box<dyn Iterator<Item = usize> + 'a>
where
    I: Iterator<Item = usize> + 'a,
{
    if !reversed {
        return Box::new(items);
    }
    let mut all = items.collect::<Vec<usize>>();
    all.reverse();
    Box::new(all.into_iter())
}

fn evens(left: usize, reversed: bool) -> usize {
    let halves = countdown(left).filter_map(|n| if n % 2 == 0 { Some(n / 2) } else { None });
    let mut digits = 0;
    for half in maybe_reversed(halves, reversed) {
        digits = digits * 10 + half;
    }
    digits
}

fn first_under(source: &mut dyn Iterator<Item = usize>, limit: usize) -> usize {
    for n in source {
        if n >= limit {
            continue;
        }
        return n;
    }
    limit
}

#[test]
fn adapts_and_boxes() {
    assert_eq!(evens(7, false), 3210);
    assert_eq!(evens(7, true), 123);
}

#[test]
fn pulls_only_what_is_asked_for() {
    let mut source = countdown(10);
    assert_eq!(first_under(&mut source, 8), 7);
    assert_eq!(source.pulled, 3);
}

#[test]
fn a_list_goes_where_any_iterator_does() {
    let mut boxed = maybe_reversed(vec![1, 2, 3].into_iter(), true);
    assert_eq!(boxed.next(), Some(3));
    assert_eq!(boxed.map(|n| n * 2).collect::<Vec<usize>>(), vec![4, 2]);
}

#[test]
fn sorts_in_place() {
    let mut words = vec!["pear", "fig", "apple"];
    words.sort_by(|a, b| a.len().cmp(&b.len()).reverse());
    assert_eq!(words, vec!["apple", "pear", "fig"]);
    words.reverse();
    assert_eq!(words, vec!["fig", "pear", "apple"]);
    words.sort();
    assert_eq!(words, vec!["apple", "fig", "pear"]);
}

fn path_order(a: &str, b: &str) -> Ordering {
    Path::new(a).cmp(Path::new(b))
}

#[test]
fn paths_compare_by_component() {
    assert_eq!(path_order("a/b", "a-b"), Ordering::Less);
    assert_eq!(path_order("a//b/.", "a/b"), Ordering::Equal);
    assert_eq!(path_order("./a", "a"), Ordering::Less);
    assert_eq!(path_order("/a", "./a"), Ordering::Less);
    assert_eq!(path_order("a", "a/b"), Ordering::Less);
}

fn first_over(left: usize, limit: usize) -> usize {
    let mut seen = 0;
    for n in countdown(left) {
        if n < limit {
            return seen;
        }
        seen += 1;
    }
    seen
}

fn last_two(mut source: Countdown) -> (usize, usize, usize) {
    let mut last = (0, 0);
    while let Some(n) = source.next() {
        last = (last.1, n);
    }
    (last.0, last.1, source.pulled)
}

#[test]
fn loops_over_a_local_iterator() {
    assert_eq!(first_over(5, 3), 2);
    assert_eq!(first_over(2, 0), 2);
    assert_eq!(last_two(countdown(3)), (1, 0, 3));
    let mut source = countdown(3);
    for n in source.by_ref() {
        if n == 1 {
            break;
        }
    }
    assert_eq!(source.left, 1);
}

struct Unescape<I> {
    it: I,
    n: usize,
}
impl<I: Iterator<Item = char>> Unescape<I> {
    fn new<T: IntoIterator<IntoIter = I>>(t: T) -> Unescape<I> {
        Unescape {
            it: t.into_iter(),
            n: 0,
        }
    }
}
impl<I: Iterator<Item = char>> Iterator for Unescape<I> {
    type Item = u8;
    fn next(&mut self) -> Option<u8> {
        let c = self.it.next()?;
        self.n += 1;
        Some(c as u8)
    }
}
fn unescape<S: AsRef<str>>(s: S) -> Vec<u8> {
    let s = s.as_ref();
    Unescape::new(s.chars()).collect()
}
#[test]
fn a_generic_type_iterates_over_its_parameter() {
    assert_eq!(unescape("ab"), [97, 98]);
}

fn numbered<I: Iterator<Item = String>>(names: I) -> Vec<String> {
    let mut out = vec![];
    for (i, name) in names.enumerate() {
        out.push(format!("{i}{name}"));
    }
    out
}

fn build<I, G>(globs: I) -> (usize, Vec<String>)
where
    I: IntoIterator<Item = G>,
    G: AsRef<str>,
{
    let mut it = globs.into_iter().peekable();
    if it.peek().is_none() {
        return (0, vec![]);
    }
    let mut len = 0;
    let mut out = vec![];
    for (i, g) in it.enumerate() {
        len += 1;
        out.push(format!("{i}:{}", g.as_ref()));
    }
    (len, out)
}

fn gathered<I: IntoIterator<Item = char>>(chars: I) -> String {
    chars.into_iter().collect()
}

fn doubled<I: IntoIterator<Item = u32>>(ns: I) -> Vec<u32> {
    ns.into_iter().map(|n| n * 2).collect()
}

struct Set {
    pats: Vec<String>,
}

impl Set {
    fn build(&self) -> (usize, Vec<String>) {
        build(self.pats.iter())
    }
}

#[test]
fn peeks_and_numbers() {
    assert_eq!(numbered(vec!["a".to_string(), "b".to_string()].into_iter()), ["0a", "1b"]);
    let set = Set { pats: vec!["x".into(), "y".into()] };
    assert_eq!(set.build(), (2, vec!["0:x".to_string(), "1:y".to_string()]));
    assert_eq!(set.build().0, 2);
    let none: Vec<String> = Vec::new();
    assert_eq!(build(none).0, 0);
    assert_eq!(gathered(vec!['a', 'b']), "ab");
    assert_eq!(doubled([1, 2]), [2, 4]);
}

/// How often each closure of an adapter over a list runs.
#[test]
fn list_adapters_stop_early() {
    let xs = [3, 4, 5, 6];
    let calls = std::cell::RefCell::new(vec![]);
    let seen = |x: &i32| {
        calls.borrow_mut().push(*x);
        *x * 2
    };
    let taken = || calls.borrow_mut().drain(..).collect::<Vec<_>>();
    assert!(xs.iter().map(seen).any(|y| y == 8));
    assert_eq!(taken(), [3, 4]);
    assert!(!xs.iter().map(seen).all(|y| y < 8));
    assert_eq!(taken(), [3, 4]);
    assert_eq!(xs.iter().map(seen).find(|y| *y > 8), Some(10));
    assert_eq!(taken(), [3, 4, 5]);
    assert_eq!(xs.iter().map(seen).position(|y| y == 6), Some(0));
    assert_eq!(taken(), [3]);
    let even = |y: i32| if y % 4 == 0 { Some(y + 1) } else { None };
    assert_eq!(xs.iter().map(seen).find_map(even), Some(9));
    assert_eq!(taken(), [3, 4]);
    assert_eq!(xs.iter().filter(|x| **x > 3).map(seen).nth(1), Some(10));
    assert_eq!(taken(), [4, 5]);
    let big = |x: &i32| (seen(x) > 8).then_some(*x);
    let (left, right) = xs.split_at(1);
    let found = right.iter().chain(left).map(big).find_map(|x| x);
    assert_eq!(found, Some(5));
    assert_eq!(taken(), [4, 5]);
    assert!(xs.iter().map(big).any(|x| x.is_some()));
    assert_eq!(taken(), [3, 4, 5]);
    // All of it runs to fill a `Vec`.
    let all: Vec<i32> = xs.iter().map(seen).collect();
    assert!(all.iter().any(|y| *y == 6));
    assert_eq!(taken(), [3, 4, 5, 6]);
}

/// As `textwrap` skips escape codes: the caller goes on after what it reads.
fn skip_code<I: Iterator<Item = char>>(ch: char, chars: &mut I) -> bool {
    if ch != '<' {
        return false;
    }
    for ch in chars {
        if ch == '>' {
            break;
        }
    }
    true
}

fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if !skip_code(ch, &mut chars) {
            out.push(ch);
        }
    }
    out
}

fn plain_at(text: &str) -> Vec<(usize, char)> {
    let mut out = vec![];
    let mut chars = text.char_indices();
    while let Some((i, ch)) = chars.next() {
        if !skip_code(ch, &mut chars.by_ref().map(|(_, ch)| ch)) {
            out.push((i, ch));
        }
    }
    out
}

#[test]
fn iterators_over_lists_lent() {
    assert_eq!(plain("a<b>c<de>"), "ac");
    assert_eq!(plain_at("a<b>c<de"), [(0, 'a'), (4, 'c')]);
    let xs = [1, 2, 3, 4, 5, 6, 7];
    let mut it = xs.iter();
    assert_eq!(it.by_ref().take(2).sum::<i32>(), 3);
    for x in it.by_ref() {
        if *x == 4 {
            break;
        }
    }
    assert_eq!(it.next(), Some(&5));
    let head: Vec<&i32> = it.by_ref().take_while(|x| **x < 6).collect();
    assert!(head.is_empty());
    assert_eq!(it.next_back(), Some(&7));
    assert_eq!(it.next(), None);
    let mut words = "a b c d".split(' ');
    assert!(words.any(|w| w == "b"));
    assert_eq!(words.by_ref().collect::<Vec<_>>(), ["c", "d"]);
    assert_eq!(words.next(), None);
    let mut ends = "xyz".chars();
    assert_eq!((ends.next_back(), ends.next(), ends.as_str()), (Some('z'), Some('x'), "y"));
}
