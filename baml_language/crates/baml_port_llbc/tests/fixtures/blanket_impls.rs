//! A trait every error has through a blanket impl, and generic methods with
//! closures.
use std::collections::BTreeMap;
use std::fmt;

#[derive(Debug, Clone, PartialEq)]
struct Failure {
    code: u32,
}
impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "failure {}", self.code)
    }
}
impl std::error::Error for Failure {}

trait Described {
    fn described(&self, what: &str) -> String;
}
impl<E: std::error::Error> Described for E {
    fn described(&self, what: &str) -> String {
        format!("{what}: {self}")
    }
}
trait Context<T> {
    fn context(self, what: &str) -> Result<T, String>;
}
impl<T, E: Described> Context<T> for Result<T, E> {
    fn context(self, what: &str) -> Result<T, String> {
        match self {
            Ok(v) => Ok(v),
            Err(e) => Err(e.described(what)),
        }
    }
}
fn check(n: u32) -> Result<u32, Failure> {
    if n > 3 {
        Err(Failure { code: n })
    } else {
        Ok(n)
    }
}
fn run(n: u32) -> Result<u32, String> {
    let v = check(n).context("checking")?;
    Ok(v + 1)
}

trait Matcher {
    type Error;
    fn find_at(&self, hay: &[u8], at: usize) -> Result<Option<(usize, usize)>, Self::Error>;
    fn find_iter_at<F>(&self, hay: &[u8], at: usize, mut matched: F) -> Result<(), Self::Error>
    where
        F: FnMut((usize, usize)) -> bool,
    {
        self.try_find_iter_at(hay, at, |m| Ok(matched(m)))
            .map(|r: Result<(), ()>| r.unwrap())
    }
    fn try_find_iter_at<F, E>(
        &self,
        hay: &[u8],
        at: usize,
        mut matched: F,
    ) -> Result<Result<(), E>, Self::Error>
    where
        F: FnMut((usize, usize)) -> Result<bool, E>,
    {
        let mut last = at;
        loop {
            if last > hay.len() {
                return Ok(Ok(()));
            }
            let m = match self.find_at(hay, last)? {
                None => return Ok(Ok(())),
                Some(m) => m,
            };
            last = m.1;
            match matched(m) {
                Ok(true) => {}
                Ok(false) => return Ok(Ok(())),
                Err(e) => return Ok(Err(e)),
            }
        }
    }
}
struct Byte(u8);
impl Matcher for Byte {
    type Error = Failure;
    fn find_at(&self, hay: &[u8], at: usize) -> Result<Option<(usize, usize)>, Failure> {
        let mut i = at;
        while i < hay.len() {
            if hay[i] == self.0 {
                return Ok(Some((i, i + 1)));
            }
            i += 1;
        }
        Ok(None)
    }
}
fn starts(hay: &[u8]) -> Vec<usize> {
    let mut out = vec![];
    Byte(b'a')
        .find_iter_at(hay, 0, |m| {
            out.push(m.0);
            true
        })
        .unwrap();
    out
}

struct Values {
    path: String,
    extra: BTreeMap<String, u32>,
}
enum Part {
    Text(String),
    Path,
    Count,
}
impl Part {
    fn push(&self, values: &Values, dest: &mut Vec<u8>) {
        match *self {
            Part::Text(ref t) => dest.extend_from_slice(t.as_bytes()),
            Part::Path => dest.extend_from_slice(values.path.as_bytes()),
            Part::Count => dest.push(values.extra.len() as u8),
        }
    }
}
fn empties() -> bool {
    let names: Vec<String> = vec![];
    Vec::<String>::new() == names
}

#[test]
fn blanket() {
    assert_eq!(run(1), Ok(2));
    assert_eq!(run(4), Err("checking: failure 4".to_string()));
}
#[test]
fn matches() {
    assert_eq!(starts(b"abca"), vec![0, 3]);
}
#[test]
fn parts() {
    let mut d = vec![];
    let v = Values {
        path: "p".into(),
        extra: BTreeMap::new(),
    };
    for p in [Part::Text("t".into()), Part::Path, Part::Count] {
        p.push(&v, &mut d);
    }
    assert_eq!(d, vec![b't', b'p', 0]);
    assert!(empties());
}
