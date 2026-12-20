//! Parts of std that little code uses.
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::io::{self, BufRead, Read};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Default, PartialEq)]
struct Limits {
    most: usize,
    names: Vec<String>,
}

#[derive(Default)]
struct Counts {
    by_name: HashMap<String, usize>,
    limits: Arc<Limits>,
    waited: Duration,
}

#[test]
fn defaults() {
    let c = Counts::default();
    assert!(c.by_name.is_empty());
    assert_eq!(*c.limits, Limits { most: 0, names: vec![] });
    assert_eq!(c.waited, Duration::from_secs(0));
    let mut seen: HashSet<u8> = Default::default();
    assert!(seen.insert(1));
    let shared: Arc<Vec<u32>> = Arc::default();
    assert_eq!(shared.len(), 0);
}

struct Span {
    start: usize,
    end: usize,
}
impl fmt::Debug for Span {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("Span").field("start", &self.start).field("end", &Some(self.end)).finish()
    }
}
struct Pair(char, &'static str);
impl fmt::Debug for Pair {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_tuple("Pair").field(&self.0).field(&self.1).finish()
    }
}
struct Hidden;
impl fmt::Debug for Hidden {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("Hidden").finish()
    }
}

#[test]
fn debug_builders() {
    assert_eq!(format!("{:?}", Span { start: 1, end: 4 }), "Span { start: 1, end: Some(4) }");
    assert_eq!(format!("{:?}", vec![Pair('a', "b\"")]), "[Pair('a', \"b\\\"\")]");
    assert_eq!(format!("{:?}", Hidden), "Hidden");
}

#[test]
fn digits() {
    assert_eq!('7'.to_digit(10), Some(7));
    assert_eq!('f'.to_digit(16), Some(15));
    assert_eq!('F'.to_digit(16), Some(15));
    assert_eq!('g'.to_digit(16), None);
    assert_eq!('8'.to_digit(8), None);
    assert!('z'.is_digit(36));
    assert!(!'/'.is_digit(10));
    assert_eq!(char::from_digit(11, 16), Some('b'));
    assert_eq!(char::from_digit(9, 10), Some('9'));
    assert_eq!(char::from_digit(9, 8), None);
    assert_eq!(char::from_u32(0x41), Some('A'));
    assert_eq!(char::from_u32(0xD800), None);
    assert_eq!(char::from_u32(0x10FFFF + 1), None);
}

#[test]
fn escapes() {
    assert!('\u{7f}'.is_control() && '\n'.is_control() && '\u{85}'.is_control());
    assert!(!' '.is_control() && !'é'.is_control());
    assert_eq!(format!("{}", '\n'.escape_debug()), "\\n");
    let text: Vec<String> = [b'a', b'\n', 0, 0xff, b'"', b'\\', b'\'', 0x7f]
        .iter()
        .map(|b| format!("{}", b.escape_ascii()))
        .collect();
    assert_eq!(text, ["a", "\\n", "\\x00", "\\xff", "\\\"", "\\\\", "\\'", "\\x7f"]);
}

#[test]
fn texts() {
    assert_eq!("héllo".split_at(3), ("hé", "llo"));
    assert_eq!("ab".split_at(2), ("ab", ""));
    let mut s = String::from("héllo");
    s.truncate(9);
    assert_eq!(s, "héllo");
    s.truncate(3);
    assert_eq!(s, "hé");
    let at: Vec<(usize, &str)> = "a-bé-c--".match_indices('-').collect();
    assert_eq!(at, [(1, "-"), (5, "-"), (7, "-"), (8, "-")]);
    let at: Vec<usize> = "aaaa".match_indices("aa").map(|(i, _)| i).collect();
    assert_eq!(at, [0, 2]);
}

#[test]
#[should_panic]
fn splits_within_a_character() {
    let _ = "é".split_at(1);
}

#[test]
fn swaps() {
    let (mut a, mut b) = (vec![1], vec![2, 3]);
    std::mem::swap(&mut a, &mut b);
    a.push(4);
    assert_eq!((a, b), (vec![2, 3, 4], vec![1]));
    let mut l = Limits { most: 1, names: vec!["x".into()] };
    let mut other = 5;
    std::mem::swap(&mut l.most, &mut other);
    assert_eq!((l.most, other), (5, 1));
}

#[test]
fn moves_within() {
    let mut xs = vec![1, 2, 3, 4, 5, 6];
    xs.copy_within(2..5, 0);
    assert_eq!(xs, [3, 4, 5, 4, 5, 6]);
    xs.copy_within(0..3, 1);
    assert_eq!(xs, [3, 3, 4, 5, 5, 6]);
    xs.copy_within(4.., 0);
    assert_eq!(xs, [5, 6, 4, 5, 5, 6]);
}

fn fill(part: &mut [u8], with: u8) -> usize {
    for b in part.iter_mut() {
        *b = with;
    }
    part.len()
}

#[test]
fn parts_of_lists() {
    let mut buf = vec![0u8; 6];
    assert_eq!(fill(&mut buf[1..3], 7), 2);
    assert_eq!(fill(&mut buf[5..], 9), 1);
    assert_eq!(buf, [0, 7, 7, 0, 0, 9]);
    let end = 2;
    assert_eq!(fill(&mut buf[..end], 1), 2);
    fill(&mut buf[end + 1..end + 2], 4);
    assert_eq!(buf, [1, 1, 7, 4, 0, 9]);
    buf[2..4].copy_from_slice(&[5, 6]);
    assert_eq!(buf, [1, 1, 5, 6, 0, 9]);
}

#[test]
fn generators() {
    let mut n = 0;
    let evens: Vec<u32> = std::iter::from_fn(|| {
        n += 2;
        if n < 9 { Some(n) } else { None }
    })
    .collect();
    assert_eq!(evens, [2, 4, 6, 8]);
    let mut made = 0;
    let lists: Vec<Vec<u8>> = std::iter::repeat_with(|| {
        made += 1;
        vec![made]
    })
    .take(3)
    .collect();
    assert_eq!(lists, [[1], [2], [3]]);
    let around: Vec<i32> = [1, 2, 3].iter().copied().cycle().take(7).collect();
    assert_eq!(around, [1, 2, 3, 1, 2, 3, 1]);
    let first = ["a", "12", "7"].iter().find_map(|s| s.parse::<i32>().ok());
    assert_eq!(first, Some(12));
    let mut total = 0;
    [1, 2, 3].iter().for_each(|x| total += x);
    assert_eq!(total, 6);
}

#[test]
fn ancestors() {
    let all: Vec<&Path> = Path::new("/a/b").ancestors().collect();
    let all: Vec<String> = all.iter().map(|p| p.display().to_string()).collect();
    assert_eq!(all, ["/a/b", "/a", "/"]);
    let all: Vec<&Path> = Path::new("a/b").ancestors().collect();
    assert_eq!(all.len(), 3);
}

#[test]
fn empty_reader() {
    let mut e = io::empty();
    let mut bytes = vec![1];
    assert_eq!(e.read_to_end(&mut bytes).unwrap(), 0);
    assert_eq!(bytes, [1]);
    assert!(io::empty().lines().next().is_none());
}

#[test]
fn maps_by_default() {
    let mut by: BTreeMap<String, Vec<u8>> = BTreeMap::default();
    by.entry("a".into()).or_default().push(1);
    assert_eq!(by["a"], [1]);
}

#[test]
fn writes_to_items() {
    let mut xs = vec![1, 2, 3];
    for x in xs.iter_mut() {
        if *x == 2 {
            continue;
        }
        *x *= 10;
    }
    assert_eq!(xs, [10, 2, 30]);
    for (i, x) in xs.iter_mut().enumerate() {
        *x += i;
        *x += 1;
    }
    assert_eq!(xs, [11, 4, 33]);
    for x in &mut xs[1..] {
        *x = 0;
    }
    assert_eq!(xs, [11, 0, 0]);
    let mut names = vec![String::from("a"), String::from("b")];
    for n in names.iter_mut() {
        n.push('!');
    }
    for n in &mut names {
        n.insert(0, '-');
    }
    assert_eq!(names, ["-a!", "-b!"]);
}

struct Buffered<B> {
    buf: B,
    pos: usize,
    len: usize,
}

impl<B: AsMut<[u8]>> Buffered<B> {
    /// Moves what is left to the start, as `encoding_rs_io` does.
    fn shift(&mut self, next: &[u8]) -> usize {
        let room = self.buf.as_mut().len();
        let buf = self.buf.as_mut();
        for (dst, src) in (self.pos..self.len).enumerate() {
            buf[dst] = buf[src];
        }
        self.len -= self.pos;
        self.pos = 0;
        let n = next.len().min(room - self.len);
        self.buf.as_mut()[self.len..self.len + n].copy_from_slice(&next[..n]);
        self.len += n;
        n
    }
}

fn fill_all(to: &mut [u8]) -> usize {
    for b in to.iter_mut() {
        *b += 1;
    }
    to.len()
}

#[test]
fn buffers_behind_as_mut() {
    let mut b = Buffered { buf: vec![1, 2, 3, 4, 5], pos: 2, len: 4 };
    assert_eq!(b.shift(&[7, 8, 9, 10]), 3);
    assert_eq!((b.buf.clone(), b.pos, b.len), (vec![3, 4, 7, 8, 9], 0, 5));
    assert_eq!(fill_all(&mut b.buf[..]), 5);
    assert_eq!(b.buf, [4, 5, 8, 9, 10]);
}

#[test]
fn pairs_with_a_cycle() {
    let names = vec!["a", "b"];
    let dealt: Vec<(u32, &str)> =
        vec![1, 2, 3, 4, 5].into_iter().rev().zip(names.iter().copied().cycle()).collect();
    assert_eq!(dealt, [(5, "a"), (4, "b"), (3, "a"), (2, "b"), (1, "a")]);
}

#[test]
fn lists_from_other_types() {
    let mut array = [1, 2, 3];
    let mut list = Vec::from(&array);
    list.push(4);
    assert_eq!(list, [1, 2, 3, 4]);
    let mut part = Vec::from(&mut array[1..]);
    part[0] = 9;
    assert_eq!((part, array), (vec![9, 3], [1, 2, 3]));
    assert_eq!(Vec::from(array), [1, 2, 3]);
    assert_eq!(Vec::from("ab"), b"ab");
    assert_eq!(Vec::<u8>::from(String::from("cd")), b"cd");
}

#[test]
fn bytes_that_are_no_text() {
    let e = String::from_utf8(b"ab\xffc".to_vec()).unwrap_err();
    assert_eq!((e.as_bytes(), e.utf8_error().valid_up_to()), (&b"ab\xffc"[..], 2));
    assert_eq!(e.to_string(), "invalid utf-8 sequence of 1 bytes from index 2");
    assert_eq!(e.into_bytes(), b"ab\xffc");
    let e = std::str::from_utf8(b"a\xe2\x82").unwrap_err();
    assert_eq!(format!("{e}"), "incomplete utf-8 byte sequence from index 1");
    assert_eq!(String::from_utf8(b"ok".to_vec()).unwrap(), "ok");
}

struct Both {
    items: std::vec::IntoIter<u8>,
}

impl Iterator for Both {
    type Item = u8;

    fn next(&mut self) -> Option<u8> {
        self.items.next()
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.items.size_hint()
    }
}

impl DoubleEndedIterator for Both {
    fn next_back(&mut self) -> Option<u8> {
        self.items.next_back()
    }
}

#[test]
fn iterators_from_both_ends() {
    let xs = vec![1, 2, 3, 4];
    let mut it = xs.iter();
    assert_eq!(it.next_back(), Some(&4));
    assert_eq!(it.next(), Some(&1));
    assert_eq!((it.len(), it.size_hint()), (2, (2, Some(2))));
    assert_eq!(xs, [1, 2, 3, 4]);
    assert_eq!(xs.iter().next_back(), Some(&4));
    let mut both = Both { items: xs.into_iter() };
    assert_eq!((both.next_back(), both.next(), both.next_back()), (Some(4), Some(1), Some(3)));
    assert_eq!(both.size_hint(), (1, Some(1)));
}

struct Shown(Box<String>, std::io::Error);

impl std::fmt::Display for Shown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use std::fmt::Write;
        self.0.fmt(f)?;
        f.write_char(':')?;
        self.1.fmt(f)
    }
}

impl std::fmt::Debug for Shown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&self.0, f)?;
        f.write_str(" ")?;
        std::fmt::Debug::fmt(&self.1, f)
    }
}

#[test]
fn formats_through_boxes() {
    let odd = std::io::Error::new(std::io::ErrorKind::Other, "odd");
    let shown = Shown(Box::new("a\"b".into()), odd);
    assert_eq!(shown.to_string(), "a\"b:odd");
    assert_eq!(format!("{shown:?}"), r#""a\"b" Custom { kind: Other, error: "odd" }"#);
}

#[derive(Debug, PartialEq)]
struct Width(u32);

impl Default for Width {
    fn default() -> Width {
        Width(80)
    }
}

#[test]
fn takes_what_has_a_default() {
    let mut w = Width(3);
    assert_eq!((std::mem::take(&mut w), w), (Width(3), Width(80)));
    let n: Result<u8, _> = "7".parse::<u8>();
    assert!(n.clone().is_ok_and(|n| n == 7) && !n.is_err_and(|_| true));
}

#[derive(Clone)]
struct Printer {
    buffer: RefCell<Vec<u8>>,
    sizes: HashMap<Vec<u8>, Vec<(usize, Cell<u32>)>>,
    last: (Vec<u8>, Cell<bool>),
}

#[test]
fn clones_share_no_cells() {
    let sizes = HashMap::from([(b"a".to_vec(), vec![(1, Cell::new(2))])]);
    let printer = Printer {
        buffer: RefCell::new(vec![1]),
        sizes,
        last: (vec![4], Cell::new(false)),
    };
    let mut other = printer.clone();
    other.buffer.borrow_mut().push(9);
    other.sizes[&b"a"[..]][0].1.set(7);
    other.last.0.push(5);
    other.last.1.set(true);
    assert_eq!(printer.buffer.borrow().len(), 1);
    assert_eq!(printer.sizes[&b"a"[..]][0].1.get(), 2);
    assert_eq!((printer.last.0.len(), printer.last.1.get()), (1, false));
    assert_eq!(other.buffer.into_inner(), [1, 9]);
    assert_eq!(other.sizes[&b"a"[..]][0].1.get(), 7);
}

struct Entry<'a> {
    file: Option<&'a str>,
    line: Option<u32>,
}

impl<'a> Entry<'a> {
    fn file(&self) -> Option<&'a str> {
        self.file
    }

    fn line(&self) -> Option<u32> {
        self.line
    }
}

/// Like `Log::log` of ripgrep's logger.
fn log(e: &Entry<'_>, out: &mut Vec<String>) {
    match (e.file(), e.line()) {
        (Some(file), Some(line)) => {
            if let Err(e) = check(file) {
                out.push(format!("bad {e}"));
                return;
            }
            out.push(format!("{file}:{line}"));
        }
        (Some(file), None) => {
            if let Err(e) = check(file) {
                out.push(format!("bad {e}"));
                return;
            }
            out.push(format!("{file}"));
        }
        _ => out.push("nothing".to_owned()),
    }
}

fn check(name: &str) -> Result<(), usize> {
    if name.contains('!') { Err(name.len()) } else { Ok(()) }
}

#[test]
fn matches_pairs_of_options() {
    let mut out = vec![];
    for (file, line) in [
        (Some("a"), Some(1)),
        (Some("b"), None),
        (None, Some(2)),
        (None, None),
        (Some("c!"), None),
        (Some("de!"), Some(3)),
    ] {
        log(&Entry { file, line }, &mut out);
    }
    assert_eq!(out, ["a:1", "b", "nothing", "nothing", "bad 2", "bad 3"]);
}

fn sums(bytes: &[u8]) -> (Vec<usize>, usize) {
    let mut out = vec![];
    let mut it = bytes.chunks_exact(3);
    while let Some(chunk) = it.next() {
        out.push(usize::from(chunk[0]) + usize::from(chunk[2]));
    }
    let rest = match it.remainder() {
        &[] => 0,
        &[a] => usize::from(a),
        &[a, b] => usize::from(a) * usize::from(b),
        _ => unreachable!("remainder must have length < 3"),
    };
    (out, rest)
}

#[test]
fn chunks() {
    assert_eq!(sums(&[1, 2, 3, 4, 5, 6]), (vec![4, 10], 0));
    assert_eq!(sums(&[1, 2, 3, 4]), (vec![4], 4));
    assert_eq!(sums(&[7, 5]), (vec![], 35));
    let lens: Vec<usize> = [1, 2, 3, 4, 5].chunks(2).map(|c| c.len()).collect();
    assert_eq!(lens, [2, 2, 1]);
}

#[test]
fn extensions() {
    let of = |p: &str| Path::new(p).extension().map(|e| e.to_string_lossy().into_owned());
    assert_eq!(of("a/b.tar.gz").as_deref(), Some("gz"));
    assert_eq!((of("a/.hidden"), of("a.b/c"), of("..")), (None, None, None));
    assert_eq!(of("x.").as_deref(), Some(""));
    let with = |p: &str, e: &str| Path::new(p).with_extension(e).display().to_string();
    assert_eq!(with("/bin/a.exe", "com"), "/bin/a.com");
    assert_eq!(with("a", "exe"), "a.exe");
    assert_eq!(with("d/a.b.c", ""), "d/a.b");
    assert_eq!(format!("{:?}", String::from_utf8_lossy(b"a\"\xff")), "\"a\\\"\u{fffd}\"");
}

struct Place {
    start: usize,
}

#[test]
fn splits_what_it_changes() {
    let mut spans = vec![Place { start: 3 }, Place { start: 5 }, Place { start: 9 }];
    let mut left = &mut spans[..];
    let mut total = 0;
    for n in [1, 2] {
        let (now, rest) = left.split_at_mut(n);
        for s in now.iter_mut() {
            s.start -= n;
        }
        total += now.len() + rest.len();
        left = rest;
    }
    let starts: Vec<usize> = spans.iter().map(|s| s.start).collect();
    assert_eq!((starts, total), (vec![2, 3, 7], 5));
}

enum Places {
    One([Place; 1]),
    Many(Vec<Place>),
}

impl Places {
    fn as_mut_slice(&mut self) -> &mut [Place] {
        match *self {
            Places::One(ref mut x) => x,
            Places::Many(ref mut x) => x,
        }
    }
}

struct Lent<'a> {
    places: &'a [Place],
}

#[test]
fn splits_what_a_method_lends() {
    let place = |start| Place { start };
    for mut places in [Places::Many(vec![place(3), place(5), place(9)]), Places::One([place(4)])] {
        let mut sums = vec![];
        let mut left = places.as_mut_slice();
        while !left.is_empty() {
            let (now, rest) = left.split_at_mut(1);
            for p in now.iter_mut() {
                p.start -= 1;
            }
            let shown = Lent { places: now };
            sums.push(shown.places.iter().map(|p| p.start).sum::<usize>());
            left = rest;
        }
        let starts: Vec<usize> = places.as_mut_slice().iter().map(|p| p.start).collect();
        assert_eq!(sums, starts);
        assert!(starts == [2, 4, 8] || starts == [3]);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Run {
    from: usize,
    to: usize,
}

/// Joins the spans that touch, in place.
fn joined(spans: &mut Vec<Run>) {
    let mut last = 0;
    for next in 1..spans.len() {
        let (before, after) = spans.split_at_mut(next);
        let kept = &mut before[last];
        let new = &after[0];
        if kept.to == new.from {
            *kept = Run { from: kept.from, to: new.to };
        } else {
            last += 1;
            if last != next {
                before[last] = *new;
            }
        }
    }
    spans.truncate(last + 1);
}

#[test]
fn writes_to_both_sides_of_a_split() {
    let span = |from, to| Run { from, to };
    let mut spans = vec![span(0, 2), span(2, 3), span(5, 6), span(6, 9), span(10, 11)];
    joined(&mut spans);
    assert_eq!(spans, [span(0, 3), span(5, 9), span(10, 11)]);

    let mut ns = [1, 2, 3, 4, 5];
    let (a, b) = ns.split_at_mut(2);
    a[0] = b[1] * 10;
    b[2] = a[1];
    b[0] += 1;
    {
        let (c, d) = b.split_at_mut(1);
        c[0] = d[0] * 2;
        d[1] += a[0];
    }
    assert_eq!(ns, [40, 2, 8, 4, 42]);
}

fn kind(c: char) -> String {
    match c {
        '\x0b' | '\x0c' | '\x7f' => format!("{:02x}", u32::from(c)),
        _ => c.to_string(),
    }
}

#[test]
fn escapes_bytes_and_repeats() {
    let escaped = |b: u8| -> Vec<u8> { std::ascii::escape_default(b).collect() };
    assert_eq!(escaped(b'a'), b"a");
    assert_eq!(escaped(b'\n'), b"\\n");
    assert_eq!(escaped(0xab), b"\\xab");
    assert_eq!(escaped(b'"'), b"\\\"");
    let shown: String = [b'x', b'\'', b'\\', 0, 0x7f]
        .iter()
        .map(|b| b.escape_ascii().to_string())
        .collect();
    assert_eq!(shown, r"x\'\\\x00\x7f");
    assert_eq!(format!("{}", std::ascii::escape_default(9)), r"\t");
    let upper: Vec<u8> = std::ascii::escape_default(0xfe)
        .enumerate()
        .map(|(i, b)| if i >= 2 { b.to_ascii_uppercase() } else { b })
        .collect();
    assert_eq!(upper, b"\\xFE");
    assert_eq!(std::iter::repeat('-').take(4).collect::<String>(), "----");
    let ones: Vec<u32> = std::iter::repeat(1).take(3).collect();
    assert_eq!(ones, [1, 1, 1]);
    assert_eq!((kind('\x0c'), kind('b')), ("0c".to_owned(), "b".to_owned()));
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Word {
    bytes: Vec<u8>,
    exact: bool,
}

#[test]
fn orders_lists_in_structs() {
    let word = |bytes: &[u8], exact| Word { bytes: bytes.to_vec(), exact };
    let mut words = vec![word(b"b", true), word(b"ab", true), word(b"a", true), word(b"ab", false)];
    words.sort();
    let sorted = [word(b"a", true), word(b"ab", false), word(b"ab", true), word(b"b", true)];
    assert_eq!(words, sorted);
    assert!(vec![1, 2] < vec![1, 2, 0]);
}

/// A tree dropped without recursion, as `regex_syntax` drops its own.
enum Tree {
    Leaf(u32),
    Node(Vec<Tree>),
}

impl Drop for Tree {
    fn drop(&mut self) {
        match *self {
            Tree::Node(ref kids) if !kids.is_empty() => {}
            _ => return,
        }
        let mut stack = vec![std::mem::replace(self, Tree::Leaf(0))];
        while let Some(mut tree) = stack.pop() {
            if let Tree::Node(ref mut kids) = tree {
                stack.extend(kids.drain(..));
            }
        }
    }
}

struct Loud(u32, std::rc::Rc<std::cell::RefCell<Vec<u32>>>);

impl Drop for Loud {
    fn drop(&mut self) {
        self.1.borrow_mut().push(self.0);
    }
}

#[test]
fn drains_what_has_a_drop() {
    let mut tree = Tree::Node(vec![Tree::Leaf(1), Tree::Node(vec![Tree::Leaf(2)])]);
    let held = match tree {
        Tree::Leaf(n) => n as usize,
        Tree::Node(ref mut kids) => {
            kids.drain(1..);
            kids.len()
        }
    };
    drop(tree);
    assert_eq!(held, 1);

    let log = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
    let mut louds: Vec<Loud> = (0..6).map(|n| Loud(n, log.clone())).collect();
    {
        let mut part = louds.drain(1..4);
        let first = part.next();
        assert_eq!(first.map(|l| l.0), Some(1));
        assert_eq!(*log.borrow(), [1]);
    }
    assert_eq!(*log.borrow(), [1, 2, 3]);
    assert_eq!(louds.len(), 3);
    louds.drain(..1);
    assert_eq!(*log.borrow(), [1, 2, 3, 0]);
}

#[test]
fn edits_lists() {
    let mut xs = vec![1u32, 2, 3, 4, 5];
    xs.swap(0, 4);
    xs.swap(1, 1);
    assert_eq!(xs, [5, 2, 3, 4, 1]);
    let rest = xs.split_off(3);
    assert_eq!((xs.as_slice(), rest.as_slice()), (&[5, 2, 3][..], &[4, 1][..]));
    assert!(xs.split_off(3).is_empty());
    let fixed: Box<[u32]> = xs.into_boxed_slice();
    assert_eq!(fixed.len(), 3);
    let mut back = fixed.iter().copied().enumerate();
    assert_eq!(back.next_back(), Some((2, 3)));
    let mut copied = rest.iter().copied();
    assert_eq!((copied.next_back(), copied.next()), (Some(1), Some(4)));
    assert_eq!(copied.next_back(), None);
}

#[test]
#[should_panic]
fn swaps_in_bounds_only() {
    let mut xs = vec![1, 2];
    xs.swap(0, 2);
}

#[test]
fn makes_arrays() {
    let bytes = [1u8, 0, 0, 0, 7];
    let four: [u8; 4] = bytes[..4].try_into().unwrap();
    assert_eq!(u32::from_le_bytes(four), 1);
    let three: Result<[u8; 3], _> = <[u8; 3]>::try_from(&bytes[..]);
    assert_eq!(three.unwrap_err().to_string(), "could not convert slice to array");
}

#[test]
fn counts_bits() {
    assert_eq!((40u32.trailing_zeros(), 0u32.trailing_zeros(), 256u32.trailing_zeros()), (3, 32, 8));
    assert_eq!((1u64 << 63).trailing_zeros(), 63);
    assert_eq!((1u8.leading_zeros(), 0u8.leading_zeros(), u64::MAX.leading_zeros()), (7, 8, 0));
    assert_eq!(((-1i32).count_ones(), 5u16.count_ones(), 5u16.count_zeros()), (32, 2, 14));
    assert_eq!((7u8.trailing_ones(), 0xf0u8.leading_ones(), 0u8.trailing_ones()), (3, 4, 0));
    assert_eq!((0usize.next_power_of_two(), 8usize.next_power_of_two(), 9u8.next_power_of_two()), (1, 8, 16));
    assert!(64u32.is_power_of_two() && !0u32.is_power_of_two() && !65usize.is_power_of_two());
    assert_eq!((1u8.checked_shl(7), 3u8.checked_shl(7), 1u8.checked_shl(8)), (Some(128), Some(128), None));
    assert_eq!((8usize.checked_shr(3), 8usize.checked_shr(64)), (Some(1), None));
}

struct Set(Vec<u8>);
impl fmt::Debug for Set {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let mut set = f.debug_set();
        for x in &self.0 {
            set.entry(x);
        }
        set.finish()
    }
}

#[test]
fn shows_sets() {
    assert_eq!(format!("{:?} {:?}", Set(vec![1, 2]), Set(vec![])), "{1, 2} {}");
}

#[test]
fn splices_lists() {
    let mut xs = vec![1u32, 2, 3, 4];
    xs.splice(1..3, std::iter::once(9));
    assert_eq!(xs, [1, 9, 4]);
    xs.splice(0..0, vec![7, 8]);
    assert_eq!(xs, [7, 8, 1, 9, 4]);
    let end = xs.len();
    let gone: Vec<u32> = xs.splice(3..end, [5, 6].iter().map(|x| x * 2)).collect();
    assert_eq!((gone, xs), (vec![9, 4], vec![7, 8, 1, 10, 12]));
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct Between {
    from: char,
    to: char,
}

#[derive(Debug, PartialEq)]
struct Ranges(Vec<Between>);

impl FromIterator<Between> for Ranges {
    fn from_iter<T: IntoIterator<Item = Between>>(it: T) -> Ranges {
        let mut ranges = Ranges(vec![]);
        for x in it {
            ranges.add(x);
        }
        ranges
    }
}

impl Ranges {
    fn add(&mut self, x: Between) {
        if let Err(i) = self.0.binary_search(&x) {
            self.0.insert(i, x);
        }
    }
}

#[test]
fn collects_into_its_own_type() {
    let range = |(from, to)| Between { from, to };
    let pairs = [('m', 'p'), ('a', 'c'), ('m', 'p'), ('a', 'b')];
    let ranges: Ranges = pairs.iter().copied().map(range).collect();
    let sorted: Vec<Between> = [('a', 'b'), ('a', 'c'), ('m', 'p')].into_iter().map(range).collect();
    assert_eq!(ranges, Ranges(sorted));
    let empty = Vec::new().into_iter().collect::<Ranges>();
    assert!(empty.0.is_empty());
    assert_eq!([2u32, 4, 6].binary_search(&6), Ok(2));
    assert_eq!([2u32, 4, 6].binary_search(&5), Err(2));
}

/// The steps from each node to the last, breadth first.
fn steps(edges: &[(usize, usize)], last: usize) -> Vec<(usize, u32)> {
    let mut queue = std::collections::VecDeque::new();
    queue.push_back((last, 0));
    let mut found: Vec<(usize, u32)> = vec![];
    while let Some((at, n)) = queue.pop_front() {
        if found.iter().any(|(node, _)| *node == at) {
            continue;
        }
        found.push((at, n));
        for (from, _) in edges.iter().filter(|(_, to)| *to == at) {
            queue.push_back((*from, n + 1));
        }
    }
    found
}

#[test]
fn queues() {
    let edges = [(0, 1), (1, 3), (2, 3), (0, 2), (4, 0)];
    assert_eq!(steps(&edges, 3), [(3, 0), (1, 1), (2, 1), (0, 2), (4, 3)]);
    let mut q = std::collections::VecDeque::with_capacity(2);
    q.push_front(1u8);
    q.push_front(2);
    q.push_back(3);
    assert_eq!((q.front(), q.back(), q.len()), (Some(&2), Some(&3), 3));
    assert_eq!((q.pop_back(), q.is_empty()), (Some(3), false));
    assert_eq!(q.iter().copied().collect::<Vec<_>>(), [2, 1]);
}

#[test]
fn shifts_by_any_count() {
    assert_eq!((0x81u8.wrapping_shl(1), 0x81u8.wrapping_shl(9)), (2, 2));
    assert_eq!((usize::MAX.wrapping_shl(1), 1usize.wrapping_shl(64)), (usize::MAX - 1, 1));
    assert_eq!(((-8i32).wrapping_shr(33), 0x80000000u32.wrapping_shr(31)), (-4, 1));
}

#[test]
fn finds_char_boundaries() {
    let s = "a\u{e9}b";
    let found: Vec<bool> = (0..6).map(|i| s.is_char_boundary(i)).collect();
    assert_eq!(found, [true, true, false, true, true, false]);
    assert!("ab".is_char_boundary(2) && !"ab".is_char_boundary(3));
}

struct Table {
    next: Vec<u32>,
}

impl Table {
    fn renumber(&mut self, row: usize, len: usize, map: impl Fn(u32) -> u32) {
        for next in self.next[row..][..len].iter_mut() {
            *next = map(*next);
        }
    }
}

fn clear(row: &mut [u32], skip: usize) {
    row[skip + 1..][1..3].copy_from_slice(&[0, 0]);
}

#[test]
fn writes_parts_of_parts() {
    let mut table = Table { next: (1..=8).collect() };
    table.renumber(2, 3, |x| x * 10);
    assert_eq!(table.next, [1, 2, 30, 40, 50, 6, 7, 8]);
    clear(&mut table.next, 3);
    assert_eq!(table.next, [1, 2, 30, 40, 50, 0, 0, 8]);
}

#[test]
#[should_panic]
fn parts_of_parts_stay_inside() {
    Table { next: vec![1, 2, 3] }.renumber(2, 2, |x| x);
}

fn after(xs: &[u32]) -> u32 {
    let len = xs.len();
    assert_ne!(0, len, "no items");
    assert_ne!(xs[0], u32::MAX);
    xs[len - 1] + 1
}

#[test]
fn asserts_outside_tests() {
    assert_eq!(after(&[1, 2]), 3);
}

#[test]
#[should_panic]
fn asserts_outside_tests_fail() {
    after(&[]);
}

#[derive(Clone, Debug, PartialEq)]
struct Settings {
    prefilter: Option<Option<String>>,
    size: Option<usize>,
}

impl Settings {
    fn over(&self, o: Settings) -> Settings {
        Settings {
            prefilter: o.prefilter.or_else(|| self.prefilter.clone()),
            size: o.size.or_else(|| self.size),
        }
    }
}

#[test]
fn falls_back_to_nested_options() {
    let set = |prefilter, size| Settings { prefilter, size };
    let base = set(Some(Some("x".to_string())), Some(1));
    assert_eq!(base.over(set(None, None)), base);
    assert_eq!(base.over(set(Some(None), Some(2))), set(Some(None), Some(2)));
    assert_eq!(set(None, None).over(set(None, None)), set(None, None));
}

/// Folds from either end, as its caller says.
fn folded<I: DoubleEndedIterator<Item = Result<u32, String>>>(
    mut it: I,
    back: bool,
) -> Result<String, String> {
    let mut out = String::new();
    loop {
        let next = if back { it.next_back() } else { it.next() };
        match next {
            Some(x) => out.push_str(&x?.to_string()),
            None => return Ok(out),
        }
    }
}

/// Takes from both ends in turn.
fn inwards<I: DoubleEndedIterator<Item = u32>>(mut it: I) -> Vec<u32> {
    let mut out = vec![];
    while let Some(x) = it.next() {
        out.push(x);
        out.extend(it.next_back());
    }
    out
}

fn passes_on<I: DoubleEndedIterator<Item = u32>>(mut it: I) -> Vec<u32> {
    it.next_back();
    inwards(it)
}

#[test]
fn iterates_from_both_ends() {
    let digits = |back| folded([1, 2, 3].iter().map(|x| Ok(x * 2)), back);
    assert_eq!((digits(false), digits(true)), (Ok("246".into()), Ok("642".into())));
    let some = |x: &u32| if *x > 2 { Err(format!("{x}!")) } else { Ok(*x) };
    assert_eq!(folded([1, 2, 3].iter().map(some), false), Err("3!".into()));
    let xs = vec![1, 2, 3, 4, 5];
    assert_eq!(inwards(xs.iter().copied()), [1, 5, 2, 4, 3]);
    assert_eq!(passes_on(xs.iter().copied().filter(|x| *x != 3)), [1, 4, 2]);
    assert_eq!(inwards(0..0), []);
    assert_eq!(xs.len(), 5);
}

/// The names of each group.
fn names<P, G, N>(groups: P) -> Vec<String>
where
    P: IntoIterator<Item = G>,
    G: IntoIterator<Item = Option<N>>,
    N: AsRef<str>,
{
    let mut out = vec![];
    for (i, group) in groups.into_iter().enumerate() {
        for name in group {
            match name {
                Some(name) => out.push(format!("{i}{}", name.as_ref())),
                None => out.push(format!("{i}-")),
            }
        }
    }
    out
}

#[test]
fn iterates_over_iterables() {
    assert_eq!(names([[Some("a"), None], [None, Some("b")]]), ["0a", "0-", "1-", "1b"]);
    let held: Vec<Vec<Option<String>>> = vec![vec![None], vec![], vec![Some("c".into())]];
    assert_eq!(names(held.iter().map(|g| g.iter().map(|x| x.as_deref()))), ["0-", "2c"]);
    assert!(names(std::iter::empty::<[Option<&str>; 0]>()).is_empty());
}

/// Gives what may be nothing.
struct Names<'a> {
    it: std::slice::Iter<'a, Option<String>>,
}

impl<'a> Iterator for Names<'a> {
    type Item = Option<&'a str>;

    fn next(&mut self) -> Option<Option<&'a str>> {
        self.it.next().map(|x| x.as_deref())
    }
}

#[test]
fn gives_nullable_items() {
    let held = vec![Some("x".to_string()), None, Some("y".to_string())];
    let mut seen = vec![];
    for (i, name) in (Names { it: held.iter() }).enumerate() {
        seen.push(format!("{i}{}", name.unwrap_or("?")));
    }
    assert_eq!(seen, ["0x", "1?", "2y"]);
    assert_eq!((Names { it: held.iter() }).filter(|x| x.is_none()).count(), 1);
}

#[test]
fn transposes() {
    let turn = |r: Result<Option<u32>, String>| r.transpose();
    assert_eq!((turn(Ok(Some(1))), turn(Ok(None))), (Some(Ok(1)), None));
    assert_eq!(turn(Err("no".into())), Some(Err("no".to_string())));
    let back = |x: Option<Result<u32, String>>| x.transpose();
    assert_eq!((back(Some(Ok(1))), back(None)), (Ok(Some(1)), Ok(None)));
    assert_eq!(back(Some(Err("no".into()))), Err("no".to_string()));
}

#[test]
fn sizes_of_pointers() {
    use std::mem::size_of;
    use std::sync::Arc;
    assert_eq!((size_of::<Option<Arc<str>>>(), size_of::<Option<Box<u32>>>()), (16, 8));
    assert_eq!((size_of::<(u8, u32, u8)>(), size_of::<Vec<String>>()), (8, 24));
    assert_eq!((size_of::<&[u8]>(), size_of::<&u8>()), (16, 8));
}

#[derive(Debug, PartialEq)]
struct TooBig(u32);

fn small_only(xs: Vec<u32>, seen: &mut Vec<u32>) -> Result<Vec<String>, TooBig> {
    let texts = xs.into_iter().map(|x| {
        seen.push(x);
        if x > 9 { Err(TooBig(x)) } else { Ok(x.to_string()) }
    });
    let texts = texts.collect::<Result<Vec<String>, TooBig>>()?;
    Ok(texts)
}

#[test]
fn collects_until_a_failure() {
    let mut seen = vec![];
    assert_eq!(small_only(vec![1, 2], &mut seen), Ok(vec!["1".into(), "2".into()]));
    assert_eq!(small_only(vec![3, 10, 4], &mut seen), Err(TooBig(10)));
    assert_eq!(seen, [1, 2, 3, 10]);
    let digits = |s: &str| s.chars().map(|c| c.to_digit(10)).collect::<Option<Vec<u32>>>();
    assert_eq!((digits("120"), digits("1x"), digits("")), (Some(vec![1, 2, 0]), None, Some(vec![])));
}

#[test]
fn orders_by_list_keys() {
    let mut sets: BTreeMap<Vec<u8>, Vec<u32>> = BTreeMap::new();
    for (i, key) in ["b", "ab", "a", "b", ""].into_iter().enumerate() {
        sets.entry(key.as_bytes().to_vec()).or_default().push(i as u32);
    }
    let sets: Vec<Vec<u32>> = sets.into_iter().map(|(_, set)| set).collect();
    assert_eq!(sets, [vec![4], vec![2], vec![1], vec![0, 3]]);
}

#[derive(Clone, Copy)]
struct Byte(u8);

impl fmt::Debug for Byte {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<{:X}>", self.0)
    }
}

#[test]
fn shows_ranges() {
    let (a, b) = ('a', 'f');
    assert_eq!(format!("{:?} {:?}", a..=b, 2u8..7), "'a'..='f' 2..7");
    assert_eq!(format!("{:?} {:?}", Byte(10)..=Byte(255), 1usize..=3), "<A>..=<FF> 1..=3");
}

fn held<T: Default, U>(of: &std::collections::HashMap<T, U>) -> usize {
    of.len()
}

#[test]
fn sizes_of_maps() {
    use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
    use std::mem::size_of;
    let names = HashMap::from([("a".to_string(), 1u8)]);
    assert_eq!(held(&names) * size_of::<HashMap<std::sync::Arc<str>, u32>>(), 48);
    let sizes = [
        size_of::<HashSet<u8>>(),
        size_of::<BTreeMap<u8, String>>(),
        size_of::<BTreeSet<u8>>(),
    ];
    assert_eq!(sizes, [48, 24, 24]);
}

fn gathered<T: IntoIterator<Item = u8>>(items: T) -> Vec<u8> {
    let found: Vec<u8> = items.into_iter().collect();
    let none = found.is_empty();
    if none { vec![9] } else { found }
}

#[test]
fn iterates_options() {
    assert_eq!(gathered(Some(3)), [3]);
    assert_eq!(gathered(None), [9]);
    assert_eq!(gathered(vec![1, 2]), [1, 2]);
    let name = Some("ab".to_string());
    let mut sizes = vec![];
    for n in &name {
        sizes.push(n.len());
    }
    sizes.extend(name.iter().map(|n| n.len() + 1));
    let next = Some(7).into_iter().chain([8]).collect::<Vec<u32>>();
    assert_eq!((sizes, next), (vec![2, 3], vec![7, 8]));
}

fn to_char(b: u8) -> char {
    char::try_from(b).unwrap()
}

#[test]
fn converts_bytes_to_chars() {
    assert_eq!([to_char(b'a'), to_char(0xe9)], ['a', '\u{e9}']);
}

fn distance(a: f64, b: f64) -> f64 {
    (a - b).abs()
}

#[test]
fn float_abs() {
    assert_eq!(distance(1.5, 4.0), 2.5);
    assert_eq!(distance(4.0, 1.5), 2.5);
    assert!(f64::INFINITY.is_infinite() && !f64::NAN.is_infinite());
    assert_eq!(f64::NEG_INFINITY.abs(), f64::INFINITY);
    assert!(f64::NAN.abs().is_nan());
    assert_eq!((-3.25f32).abs(), 3.25);
}

fn limits_or_default(found: Option<Limits>) -> Limits {
    found.unwrap_or_default()
}

#[test]
fn option_default_of_a_local_type() {
    assert_eq!(limits_or_default(None), Limits::default());
    let given = Limits { most: 3, names: vec!["a".into()] };
    assert_eq!(limits_or_default(Some(given)).most, 3);
    let text: Option<String> = None;
    assert_eq!(text.unwrap_or_default(), "");
}

fn scaled(factor: f64) -> String {
    format!("--scale {factor} [{factor:>6}] [{:<5}]", factor / 2.0)
}

#[test]
fn shows_floats() {
    assert_eq!(scaled(2.0), "--scale 2 [     2] [1    ]");
    assert_eq!(scaled(0.1), "--scale 0.1 [   0.1] [0.05 ]");
    let shown: Vec<String> = [1e21, 1e-7, -0.0, 0.1 + 0.2, 5e-324, 1.5, -2.25, 1e16]
        .iter()
        .map(|x: &f64| x.to_string())
        .collect();
    assert_eq!(
        shown,
        [
            "1000000000000000000000",
            "0.0000001",
            "-0",
            "0.30000000000000004",
            &format!("0.{}5", "0".repeat(323)),
            "1.5",
            "-2.25",
            "10000000000000000",
        ]
    );
    assert_eq!(f64::INFINITY.to_string(), "inf");
    assert_eq!(format!("{} {}", f64::NEG_INFINITY, f64::NAN), "-inf NaN");
}

#[test]
fn replaces_the_first() {
    assert_eq!("a-b-c-d".replacen("-", "+", 2), "a+b+c-d");
    assert_eq!("a-b".replacen("-", "", 5), "ab");
    assert_eq!("abc".replacen("x", "y", 1), "abc");
    assert_eq!("ab".replacen("", "_", 2), "_a_b");
    assert_eq!("ab".replacen("", "_", 9), "_a_b_");
    assert_eq!("aaa".replacen("aa", "b", 0), "aaa");
}

#[test]
fn repeats_lists() {
    assert_eq!([1u8, 2].repeat(3), [1, 2, 1, 2, 1, 2]);
    assert_eq!(7u16.to_le_bytes().repeat(2), [7, 0, 7, 0]);
    let none: Vec<char> = ['a'].repeat(0);
    assert!(none.is_empty());
}

fn checked(text: &str) -> Result<usize, String> {
    if text.is_empty() { Err("empty".into()) } else { Ok(text.len()) }
}

#[test]
fn drops_by_name() {
    assert_eq!(checked("ab").map(drop), Ok(()));
    assert_eq!(checked("").map(drop), Err("empty".to_string()));
    assert_eq!(Some(3).map(std::mem::drop), Some(()));
}

trait Cut {
    fn cut<'a>(&self, text: &'a str) -> &'a str;
}
impl Cut for std::ops::RangeTo<u32> {
    fn cut<'a>(&self, text: &'a str) -> &'a str {
        &text[..self.end as usize]
    }
}
impl Cut for std::ops::RangeToInclusive<usize> {
    fn cut<'a>(&self, text: &'a str) -> &'a str {
        &text[..self.end + 1]
    }
}

#[test]
fn reads_the_end_of_a_range() {
    let scheme_end = 5u32;
    assert_eq!((..scheme_end).cut("https://example"), "https");
    assert_eq!((..=1usize).cut("https"), "ht");
    let to = ..=7u8;
    assert_eq!(to.end, 7);
}
