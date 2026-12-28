//! Shapes `baml check` rejected in ripgrep's crates.
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limited {
    before: usize,
    after: usize,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContextMode {
    Passthru,
    Limited(Limited),
}
impl ContextMode {
    pub fn set_after(&mut self, lines: usize) {
        match *self {
            ContextMode::Passthru => {
                *self = ContextMode::Limited(Limited { before: 0, after: lines })
            }
            ContextMode::Limited(Limited { ref mut after, .. }) => *after = lines,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Search {
    Standard,
    Json,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Search(Search),
    Files,
    Types,
}
impl Mode {
    pub fn update(&mut self, new: Mode) {
        match *self {
            Mode::Search(_) => *self = new,
            _ => {
                if !matches!(new, Mode::Search(_)) {
                    *self = new;
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position {
    pub offset: usize,
    pub line: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    start: u8,
    end: u8,
}
impl Ord for Span {
    fn cmp(&self, other: &Span) -> std::cmp::Ordering {
        (&self.start, &self.end).cmp(&(&other.start, &other.end))
    }
}
impl PartialOrd for Span {
    fn partial_cmp(&self, other: &Span) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

fn ngrams(flag: &str) -> BTreeSet<String> {
    let slice = [flag, flag].concat();
    let seq = slice.chars();
    seq.map(|c| c.to_string()).collect()
}
fn jaccard(a: &BTreeSet<String>, b: &BTreeSet<String>) -> f64 {
    let union = u32::try_from(a.union(b).count()).expect("fits");
    let inter = u32::try_from(a.intersection(b).count()).expect("fits");
    f64::from(inter) / f64::from(union)
}

pub fn file_name<P: AsRef<Path> + ?Sized>(path: &P) -> String {
    let path = path.as_ref();
    path.to_string_lossy().into_owned()
}
pub fn apply<F: FnMut(usize) -> bool>(n: usize, mut f: F) -> usize {
    let mut k = 0;
    for i in 0..n {
        if f(i) {
            k += 1;
        }
    }
    k
}
pub fn forward<F>(n: usize, f: F) -> usize
where
    F: FnMut(usize) -> bool,
{
    apply(n, f)
}

struct Seen {
    names: HashSet<String>,
}
impl Seen {
    fn add(&mut self, name: &str) {
        self.names.insert(name.to_string());
    }
    fn add_new(&mut self, name: &str) {
        if !self.names.contains(name) {
            self.names.insert(name.to_string());
        }
    }
}

fn digits(n: u32) -> &'static str {
    match (n, n % 2) {
        (0, _) => "zero",
        (_, 0) => "even",
        _ => "odd",
    }
}

#[test]
fn modes() {
    let mut m = ContextMode::Passthru;
    m.set_after(3);
    assert_eq!(m, ContextMode::Limited(Limited { before: 0, after: 3 }));
    m.set_after(4);
    assert_eq!(m, ContextMode::Limited(Limited { before: 0, after: 4 }));
    let mut m = Mode::Search(Search::Standard);
    m.update(Mode::Files);
    assert_eq!(m, Mode::Files);
    m.update(Mode::Search(Search::Json));
    assert_eq!(m, Mode::Files);
    m.update(Mode::Types);
    assert_eq!(m, Mode::Types);
}
#[test]
fn order() {
    let a = Position { offset: 1, line: 5 };
    let b = Position { offset: 2, line: 1 };
    assert!(a < b);
    assert_eq!(a.max(b), b);
    let s = Span { start: 1, end: 3 };
    let t = Span { start: 1, end: 2 };
    assert!(s > t);
    let mut v = vec![s, t];
    v.sort();
    assert_eq!(v, vec![t, s]);
}
#[test]
fn sets() {
    assert_eq!(ngrams("ab").len(), 2);
    assert_eq!(jaccard(&ngrams("ab"), &ngrams("bc")) * 3.0, 1.0);
}
#[test]
fn bounds() {
    let root = PathBuf::from("a/b");
    assert_eq!(file_name(&root), "a/b");
    assert_eq!(file_name("x"), "x");
    assert_eq!(forward(5, |i| i > 2), 2);
}
#[test]
fn seen() {
    let mut s = Seen { names: HashSet::new() };
    s.add("x");
    s.add_new("x");
    s.add_new("y");
    assert_eq!(s.names.len(), 2);
}
#[test]
fn tuples() {
    assert_eq!(digits(0), "zero");
    assert_eq!(digits(2), "even");
    assert_eq!(digits(3), "odd");
}
