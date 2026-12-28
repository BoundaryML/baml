//! Byte slices, text made of bytes, and what is wrong with it.
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;

fn trim_dot_slash(path: &[u8]) -> &[u8] {
    path.strip_prefix(b"./").unwrap_or(path)
}

fn complete(bytes: &[u8]) -> (usize, Option<usize>) {
    match std::str::from_utf8(bytes) {
        Ok(s) => (s.len(), Some(0)),
        Err(e) => (e.valid_up_to(), e.error_len()),
    }
}

fn find(sorted: &[u32], x: u32) -> Result<usize, usize> {
    sorted.binary_search_by(|y| y.cmp(&x))
}

#[test]
fn prefixes_and_suffixes() {
    assert_eq!(trim_dot_slash(b"./a"), b"a");
    assert_eq!(trim_dot_slash(b"a"), b"a");
    assert!(b"abc".starts_with(b"ab"));
    assert!(!b"abc".starts_with(b"abcd"));
    assert!(b"abc".ends_with(b"bc"));
    assert_eq!(b"abc".strip_suffix(b"c"), Some(&b"ab"[..]));
    assert_eq!(b"abc".strip_suffix(b"x"), None);
    let (a, b) = b"abc".split_at(1);
    assert_eq!((a, b), (&b"a"[..], &b"bc"[..]));
}

#[test]
#[should_panic]
fn a_split_past_the_end() {
    let xs = vec![1u8, 2];
    let (a, _) = xs.split_at(3);
    assert_eq!(a.len(), 3);
}

#[test]
fn searches() {
    let xs = [1, 3, 3, 3, 7, 9];
    assert_eq!(find(&xs, 1), Ok(0));
    assert_eq!(find(&xs, 3), Ok(3));
    assert_eq!(find(&xs, 4), Err(4));
    assert_eq!(find(&xs, 0), Err(0));
    assert_eq!(find(&xs, 10), Err(6));
    assert_eq!(find(&[], 1), Err(0));
}

#[test]
fn where_the_text_ends() {
    assert_eq!(complete("caf\u{e9}".as_bytes()), (5, Some(0)));
    assert_eq!(complete(b"ab\xff"), (2, Some(1)));
    assert_eq!(complete(b"ab\xe2\x82"), (2, None));
    assert_eq!(complete(b"ab\xe2\x82x"), (2, Some(2)));
    assert_eq!(complete(b"\xed\xa0\x80"), (0, Some(1)));
    assert_eq!(complete(b"\xf0\x9f\x98"), (0, None));
    assert_eq!(complete(b"\xc0\x80"), (0, Some(1)));
}

#[test]
fn lossy_text() {
    assert_eq!(String::from_utf8_lossy(b"caf\xc3\xa9\xff!"), "caf\u{e9}\u{fffd}!");
    assert_eq!(String::from_utf8_lossy(b"a\xe2\x82"), "a\u{fffd}");
    assert_eq!(String::from_utf8_lossy(b"\xe2\x82x"), "\u{fffd}x");
}

#[test]
fn os_text() {
    let name: &OsStr = OsStr::from_bytes(b"it's");
    let owned = OsString::from_vec(b"b\"c".to_vec());
    assert_eq!(format!("{:?}", Path::new(name)), "\"it's\"");
    assert_eq!(format!("{:?}", owned), "\"b\\\"c\"");
    assert_eq!(owned.into_vec(), b"b\"c");
}

#[test]
fn characters() {
    let found: Vec<(usize, char)> = "a\u{e9}b".char_indices().collect();
    assert_eq!(found, vec![(0, 'a'), (1, '\u{e9}'), (3, 'b')]);
    assert_eq!('\u{e9}'.len_utf8(), 2);
    let lines: Vec<&str> = "a,b,".split_terminator(',').collect();
    assert_eq!(lines, vec!["a", "b"]);
    assert!(Some(3).is_some_and(|n| n > 2));
    assert!(!None::<u32>.is_some_and(|n| n > 2));
    let xs = [1, 2, 3, 4];
    assert_eq!(&xs[..=1], &[1, 2]);
}

struct Class {
    from: char,
    to: char,
}

impl Class {
    fn holds(&self, c: char) -> bool {
        (self.from..=self.to).contains(&c)
    }
    fn all(&self) -> String {
        let mut out = String::new();
        for c in self.from..=self.to {
            out.push(c);
        }
        out
    }
}

#[test]
fn character_ranges() {
    let class = Class { from: 'a', to: 'd' };
    assert!(class.holds('a') && class.holds('d') && !class.holds('e'));
    assert_eq!(class.all(), "abcd");
    assert_eq!(('a'..'c').collect::<String>(), "ab");
    let last = Class { from: '\u{10fffe}', to: '\u{10ffff}' };
    assert!(last.holds('\u{10ffff}') && !last.holds('a'));
    assert_eq!(last.all().chars().count(), 2);
    let over_surrogates = Class { from: '\u{d7ff}', to: '\u{e000}' };
    assert_eq!(over_surrogates.all(), "\u{d7ff}\u{e000}");
}

#[test]
fn orders_and_keys() {
    let (a, b): (&[u8], &[u8]) = (b"abc", b"abd");
    assert_eq!(a.cmp(b), std::cmp::Ordering::Less);
    assert_eq!(a.partial_cmp(a), Some(std::cmp::Ordering::Equal));
    let table = [(1, 'a'), (4, 'b'), (9, 'c')];
    assert_eq!(table.binary_search_by_key(&4, |&(n, _)| n), Ok(1));
    assert_eq!(table.binary_search_by_key(&5, |&(n, _)| n), Err(2));
    assert!(1.5f64.is_finite() && !f64::NAN.is_finite());
}

/// Bytes that are mostly text, with the comparisons `bstr` gives its own.
#[derive(Clone, Debug)]
struct Raw {
    bytes: Vec<u8>,
}

impl AsRef<[u8]> for Raw {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

impl<'a> PartialEq<&'a str> for Raw {
    fn eq(&self, other: &&'a str) -> bool {
        let other: &[u8] = other.as_ref();
        PartialEq::eq(self.bytes.as_slice(), other)
    }
}

impl PartialEq<Raw> for String {
    fn eq(&self, other: &Raw) -> bool {
        let this: &[u8] = self.as_ref();
        PartialEq::eq(this, other.bytes.as_slice())
    }
}

impl<'a> PartialOrd<&'a Raw> for Raw {
    fn partial_cmp(&self, other: &&'a Raw) -> Option<std::cmp::Ordering> {
        let other: &[u8] = (&**other).as_ref();
        PartialOrd::partial_cmp(self.bytes.as_slice(), other)
    }
}

impl<'a> PartialEq<&'a Raw> for Raw {
    fn eq(&self, other: &&'a Raw) -> bool {
        self.bytes == other.bytes
    }
}

trait FromText {
    fn of_bytes(b: &[u8]) -> Self;
    fn of_text(s: &str) -> Vec<u8> {
        s.as_bytes().to_vec()
    }
    fn of_upper(s: &str) -> Self
    where
        Self: Sized,
    {
        Self::of_bytes(s.to_ascii_uppercase().as_bytes())
    }
}

impl FromText for Raw {
    fn of_bytes(b: &[u8]) -> Raw {
        Raw { bytes: b.to_vec() }
    }
}

#[test]
fn compares_text_with_bytes() {
    let raw = Raw { bytes: Raw::of_text("caf\u{e9}") };
    assert!(raw == "caf\u{e9}");
    assert!(!(raw == "cafe"));
    assert!("caf\u{e9}".to_string() == raw);
    let upper = Raw::of_upper("b");
    assert_eq!(upper.partial_cmp(&&raw), Some(std::cmp::Ordering::Less));
    assert!(raw > &upper);
}

/// Like `grep_searcher::line_buffer::LineBuffer`.
struct Filled {
    buf: Vec<u8>,
    end: usize,
}

fn upper_first(bytes: &mut [u8], from: u8) -> Option<usize> {
    let i = bytes.iter().position(|b| *b == from)?;
    bytes[i] = bytes[i].to_ascii_uppercase();
    Some(i)
}

struct Feed(Vec<u8>);

impl std::io::Read for Feed {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.0.len().min(buf.len());
        buf[..n].copy_from_slice(&self.0[..n]);
        self.0.drain(..n);
        Ok(n)
    }
}

trait AsMutBytes {
    fn as_mut_bytes_of(&mut self) -> &mut [u8];
}

impl AsMutBytes for [u8] {
    fn as_mut_bytes_of(&mut self) -> &mut [u8] {
        self
    }
}

impl Filled {
    fn free(&mut self) -> &mut [u8] {
        &mut self.buf[self.end..]
    }

    fn fill<R: std::io::Read>(&mut self, mut from: R) -> std::io::Result<usize> {
        let n = from.read(self.free().as_mut_bytes_of())?;
        let old = self.end;
        self.end += n;
        let new = &mut self.buf[old..self.end];
        let first = upper_first(new, b'a');
        if first.is_some() {
            upper_first(new, b'b');
        }
        new[0] = b'>';
        Ok(new.iter().filter(|b| b.is_ascii_uppercase()).count())
    }
}

#[test]
fn parts_of_lists_outlive_a_call() {
    let mut filled = Filled {
        buf: vec![b'.'; 8],
        end: 1,
    };
    assert_eq!(filled.fill(Feed(b"xabc".to_vec())).unwrap(), 2);
    assert_eq!(filled.buf, b".>ABc...");
    assert_eq!(filled.end, 5);
    let free = filled.free();
    free[2] = b'!';
    assert_eq!(free.len(), 3);
    assert_eq!(filled.buf, b".>ABc..!");
}

/// Like `bstr`'s unescaping.
fn after(prefix: &[u8], a: char, b: char) -> ([u8; 11], usize) {
    let mut buf = [0; 11];
    buf[..prefix.len()].copy_from_slice(prefix);
    let first = a.encode_utf8(&mut buf[prefix.len()..]).len();
    let second = b.encode_utf8(&mut buf[prefix.len() + first..]).len();
    (buf, prefix.len() + first + second)
}

#[test]
fn chars_in_a_buffer() {
    let (buf, len) = after(b"x", 'a', '\u{e9}');
    assert_eq!((&buf[..len], buf[len]), (&b"xa\xc3\xa9"[..], 0));
    assert_eq!(after(b"", '\u{20ac}', 'b').1, 4);
}
