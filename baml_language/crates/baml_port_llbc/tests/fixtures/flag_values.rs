//! Nested tests of one value, sets of slices, and integers read from text.
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};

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
                if !matches!(*self, Mode::Search(_)) {
                    *self = new;
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Regex {
    pat: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Matcher {
    Rust(Regex),
}
impl Matcher {
    fn pat(&self) -> &str {
        match *self {
            Matcher::Rust(ref m) => &m.pat,
        }
    }
}
fn matcher(p: &str) -> Result<Matcher, String> {
    if p.is_empty() {
        return Err("empty".to_string());
    }
    Ok(Matcher::Rust(Regex { pat: p.to_string() }))
}

fn string(v: OsString) -> Result<String, String> {
    let Ok(s) = v.into_string() else { return Err("value is not valid UTF-8".to_string()) };
    Ok(s)
}
fn text(v: &OsStr) -> Result<&str, String> {
    let Some(s) = v.to_str() else { return Err("value is not valid UTF-8".to_string()) };
    Ok(s)
}
fn size(v: &OsStr) -> Result<usize, String> {
    text(v)?.parse().map_err(|_| "value is not a valid number".to_string())
}
#[derive(Default)]
struct Low {
    limit: Option<usize>,
    heading: Option<bool>,
}
fn update(v: OsString, args: &mut Low) -> Result<(), String> {
    args.limit = Some(size(&v)?);
    args.heading = Some(true);
    Ok(())
}

type BagOfWords<'a> = BTreeSet<Cow<'a, [u8]>>;
fn jaccard_index(a: &BagOfWords<'_>, b: &BagOfWords<'_>) -> f64 {
    let union = u32::try_from(a.union(b).count()).expect("few");
    let intersection = u32::try_from(a.intersection(b).count()).expect("few");
    f64::from(intersection) / f64::from(union)
}
fn ngrams(flag_name: &str) -> BagOfWords<'_> {
    let slice = flag_name.as_bytes();
    let seq: Vec<Cow<[u8]>> = match slice.len() {
        0 => vec![Cow::Owned(b"!!!".to_vec())],
        1 => vec![Cow::Owned(vec![slice[0], b'!', b'!'])],
        2 => vec![Cow::Owned(vec![slice[0], slice[1], b'!'])],
        _ => slice.windows(3).map(Cow::Borrowed).collect(),
    };
    BTreeSet::from_iter(seq)
}
fn choices() -> Vec<String> {
    const CHOICES: &[&str] = &["a", "b"];
    static BORROWED: std::sync::LazyLock<Vec<String>> =
        std::sync::LazyLock::new(|| CHOICES.iter().map(|n| format!("{n}:")).collect());
    BORROWED.clone()
}

#[test]
fn flags() {
    let mut m = Mode::Search(Search::Json);
    m.update(Mode::Files);
    m.update(Mode::Types);
    assert_eq!(m, Mode::Types);
    assert_eq!(matcher("x").unwrap().pat(), "x");
    assert!(matcher("").is_err());
    assert_eq!(string(OsString::from("v")).unwrap(), "v");
    let mut low = Low::default();
    update(OsString::from("12"), &mut low).unwrap();
    assert_eq!(low.limit, Some(12));
    assert_eq!(low.heading, Some(true));
    assert!(update(OsString::from("x"), &mut low).is_err());
}
#[test]
fn similar() {
    assert_eq!(ngrams("a").len(), 1);
    assert_eq!(ngrams("abcd").len(), 2);
    assert!(jaccard_index(&ngrams("abcd"), &ngrams("abce")) > 0.3);
    assert!(jaccard_index(&ngrams("abcd"), &ngrams("xyz")) < 0.1);
    assert_eq!(choices(), ["a:", "b:"]);
}

#[test]
fn parses_integers() {
    let error = |r: Result<u8, std::num::ParseIntError>| r.unwrap_err().to_string();
    assert_eq!("+12".parse::<u8>(), Ok(12));
    assert_eq!("-128".parse::<i8>(), Ok(-128));
    assert_eq!("18446744073709551615".parse::<u64>(), Ok(u64::MAX));
    assert_eq!(u32::from_str_radix("fF", 16), Ok(255));
    assert_eq!(error("".parse()), "cannot parse integer from empty string");
    assert_eq!(error("-1".parse()), "invalid digit found in string");
    assert_eq!(error("+".parse()), "invalid digit found in string");
    assert_eq!(error("256".parse()), "number too large to fit in target type");
    let low = "-129".parse::<i8>().unwrap_err().to_string();
    assert_eq!(low, "number too small to fit in target type");
}

#[test]
fn splits_text() {
    assert_eq!("k=v=w".split_once('='), Some(("k", "v=w")));
    assert_eq!("k=v=w".rsplit_once("="), Some(("k=v", "w")));
    assert_eq!("kv".split_once('='), None);
    assert_eq!("\u{e9}a-b".find('-'), Some(3));
    assert_eq!("a-\u{e9}-b".rfind("-"), Some(4));
    assert_eq!("--flag".strip_prefix("--"), Some("flag"));
    assert_eq!("flag".strip_prefix("--"), None);
    assert_eq!("a.rs".strip_suffix(".rs"), Some("a"));
    assert_eq!("a,,b".split(',').collect::<Vec<_>>(), ["a", "", "b"]);
    assert_eq!("ab".split("").collect::<Vec<_>>(), ["", "a", "b", ""]);
    assert_eq!("ab".repeat(2), "abab");
    assert_eq!((low().limit.is_none()).then(|| 3), Some(3));
    assert_eq!(false.then_some(3), None);
}

fn low() -> Low {
    Low::default()
}
