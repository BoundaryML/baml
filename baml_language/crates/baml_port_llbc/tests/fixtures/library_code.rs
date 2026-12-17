//! Shapes of code in the libraries ripgrep uses.

use std::cell::RefCell;
use std::io::{self, Write};

/// `textwrap::line_ending`.
struct NonEmptyLines<'a>(&'a str);

impl<'a> Iterator for NonEmptyLines<'a> {
    type Item = (&'a str, Option<bool>);

    fn next(&mut self) -> Option<Self::Item> {
        while let Some(lf) = self.0.find('\n') {
            if lf == 0 || (lf == 1 && self.0.as_bytes()[lf - 1] == b'\r') {
                self.0 = &self.0[(lf + 1)..];
                continue;
            }
            let trimmed = match self.0.as_bytes()[lf - 1] {
                b'\r' => (&self.0[..(lf - 1)], Some(true)),
                _ => (&self.0[..lf], Some(false)),
            };
            self.0 = &self.0[(lf + 1)..];
            return Some(trimmed);
        }
        if self.0.is_empty() {
            None
        } else {
            let line = std::mem::take(&mut self.0);
            Some((line, None))
        }
    }
}

#[test]
fn skips_empty_lines() {
    let lines: Vec<_> = NonEmptyLines("a\r\n\n\r\nbc\nd").collect();
    assert_eq!(lines, [("a", Some(true)), ("bc", Some(false)), ("d", None)]);
}

/// `textwrap::core`.
#[derive(Debug, PartialEq, Clone, Copy)]
struct Word<'a> {
    word: &'a str,
    width: usize,
}

impl<'a> Word<'a> {
    fn from(word: &'a str) -> Word<'a> {
        Word {
            word,
            width: word.len(),
        }
    }

    fn break_apart<'b>(&'b self, line_width: usize) -> impl Iterator<Item = Word<'a>> + 'b {
        let mut offset = 0;
        std::iter::from_fn(move || {
            if offset >= self.word.len() {
                return None;
            }
            let end = (offset + line_width).min(self.word.len());
            let part = Word::from(&self.word[offset..end]);
            offset = end;
            Some(part)
        })
    }
}

fn break_words<'a, I>(words: I, line_width: usize) -> Vec<Word<'a>>
where
    I: IntoIterator<Item = Word<'a>>,
{
    let mut shortened_words = Vec::new();
    for word in words {
        if word.width > line_width {
            shortened_words.extend(word.break_apart(line_width));
        } else {
            shortened_words.push(word);
        }
    }
    shortened_words
}

#[test]
fn breaks_long_words() {
    let words = break_words([Word::from("ab"), Word::from("cdefg")], 2);
    let words: Vec<&str> = words.iter().map(|w| w.word).collect();
    assert_eq!(words, ["ab", "cd", "ef", "g"]);
}

/// `termcolor::BufferWriter`.
enum Stream {
    Out(Vec<u8>),
    Err(Vec<u8>),
}

impl Write for Stream {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        match self {
            Stream::Out(s) | Stream::Err(s) => s.extend_from_slice(b),
        }
        Ok(b.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Lossy<W> {
    wtr: W,
    writes: usize,
}

impl<W: Write> Lossy<W> {
    fn new(wtr: W) -> Lossy<W> {
        Lossy { wtr, writes: 0 }
    }
}

impl<W: Write> Write for Lossy<W> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.writes += 1;
        self.wtr.write(b)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.wtr.flush()
    }
}

enum Inner<W> {
    Plain(Lossy<W>),
    Twice(Lossy<W>),
}

struct Standard {
    wtr: Inner<Stream>,
}

impl Write for Standard {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        match &mut self.wtr {
            Inner::Plain(w) => w.write(b),
            Inner::Twice(w) => {
                w.write_all(b)?;
                w.write(b)
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.wtr {
            Inner::Plain(w) | Inner::Twice(w) => w.flush(),
        }
    }
}

fn written(s: &Standard) -> (String, usize) {
    let (Inner::Plain(w) | Inner::Twice(w)) = &s.wtr;
    let (Stream::Out(b) | Stream::Err(b)) = &w.wtr;
    (String::from_utf8_lossy(b).into_owned(), w.writes)
}

struct Buffers {
    made: RefCell<usize>,
    twice: bool,
}

impl Buffers {
    fn print(&self, b: &[u8]) -> io::Result<(String, usize)> {
        *self.made.borrow_mut() += 1;
        let inner = Lossy::new(if b.len() > 2 {
            Stream::Err(vec![])
        } else {
            Stream::Out(vec![])
        });
        let mut s = Standard {
            wtr: if self.twice {
                Inner::Twice(inner)
            } else {
                Inner::Plain(inner)
            },
        };
        s.write_all(b)?;
        s.flush()?;
        Ok(written(&s))
    }
}

#[test]
fn writes_to_an_enum() {
    for (twice, want) in [(false, ("abc", 1)), (true, ("abcabc", 2))] {
        let buffers = Buffers {
            made: RefCell::new(0),
            twice,
        };
        let (text, writes) = buffers.print(b"abc").unwrap();
        assert_eq!((text.as_str(), writes), want);
        assert_eq!(*buffers.made.borrow(), 1);
    }
}

/// `serde_json::read::build_hex_table`.
const fn hex_table(shift: usize) -> [i16; 256] {
    let mut table = [0; 256];
    let mut ch = 0;
    while ch < 256 {
        table[ch] = match ch as u8 {
            b'0'..=b'9' => ((ch as u8 - b'0') as i16) << shift,
            b'a'..=b'f' => ((ch as u8 - b'a' + 10) as i16) << shift,
            _ => -1,
        };
        ch += 1;
    }
    table
}

#[test]
fn builds_tables() {
    let table = hex_table(4);
    assert_eq!((table[48], table[57], table[102], table[0]), (0, 144, 240, -1));
}

/// `bstr`'s `Debug for BStr`.
#[repr(transparent)]
struct Bytes {
    bytes: [u8],
}

impl Bytes {
    fn new(bytes: &[u8]) -> &Bytes {
        unsafe { &*(bytes as *const [u8] as *const Bytes) }
    }

    fn char_indices(&self) -> impl Iterator<Item = (usize, usize, char)> + '_ {
        let mut at = 0;
        std::iter::from_fn(move || {
            let b = *self.bytes.get(at)?;
            at += 1;
            let ch = if b < 0x80 { b as char } else { '\u{FFFD}' };
            Some((at - 1, at, ch))
        })
    }
}

impl std::ops::Index<std::ops::Range<usize>> for Bytes {
    type Output = Bytes;

    fn index(&self, r: std::ops::Range<usize>) -> &Bytes {
        Bytes::new(&self.bytes[r])
    }
}

impl std::fmt::Debug for Bytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "\"")?;
        for (s, e, ch) in self.char_indices() {
            match ch {
                '\0' => write!(f, "\\0")?,
                '\x01'..='\x7f' => {
                    write!(f, "{}", (ch as u8).escape_ascii())?;
                }
                '\u{FFFD}' => {
                    for &b in &self[s..e].bytes {
                        write!(f, "\\x{:02x}", b)?;
                    }
                }
                _ => {
                    write!(f, "{}", ch.escape_debug())?;
                }
            }
        }
        write!(f, "\"")?;
        Ok(())
    }
}

#[test]
fn shows_bytes() {
    let shown = format!("{:?}", Bytes::new(b"a\n\0\xff\""));
    assert_eq!(shown, "\"a\\n\\0\\xff\\\"\"");
}

/// `ignore::walk::WalkBuilder::max_depth`.
#[derive(Default)]
struct Depths {
    min: Option<usize>,
    max: Option<usize>,
}

impl Depths {
    fn max(&mut self, depth: Option<usize>) -> &mut Depths {
        self.max = depth;
        if self.min.is_some() && self.max.is_some() && self.max < self.min {
            self.max = self.min;
        }
        self
    }
}

#[test]
fn orders_options() {
    let mut d = Depths { min: Some(3), max: None };
    assert_eq!(d.max(Some(2)).max, Some(3));
    assert_eq!(d.max(Some(5)).max, Some(5));
    assert_eq!(d.max(None).max, None);
    assert!(None < Some(0) && Some("a") <= Some("a") && Some(1) > None);
    assert_eq!(Some(2).cmp(&Some(1)), std::cmp::Ordering::Greater);
}

/// `ignore::types::Types`.
#[derive(Clone, Debug)]
enum Selection<T> {
    Select(String, T),
    Negate(String, T),
}

impl<T> Selection<T> {
    fn inner(&self) -> &T {
        match self {
            Selection::Select(_, t) | Selection::Negate(_, t) => t,
        }
    }
}

#[derive(Clone, Debug)]
struct Globs {
    globs: Vec<String>,
}

#[derive(Clone, Debug)]
struct Types {
    selections: Vec<Selection<Globs>>,
    matches: std::sync::Arc<Vec<usize>>,
}

#[test]
fn clones_generic_enums() {
    let glob = |g: &str| Globs {
        globs: vec![g.to_owned()],
    };
    let mut types = Types {
        selections: vec![
            Selection::Select("rust".into(), glob("*.rs")),
            Selection::Negate("c".into(), glob("*.c")),
        ],
        matches: std::sync::Arc::new(vec![1]),
    };
    let old = types.clone();
    if let Selection::Select(name, g) = &mut types.selections[0] {
        name.push('!');
        g.globs.push("*.rlib".into());
    }
    let count = |t: &Types| t.selections.iter().map(|s| s.inner().globs.len()).sum::<usize>();
    assert_eq!((count(&old), count(&types), old.matches.len()), (2, 3, 1));
}

/// `textwrap::word_splitters::split_words`.
fn split_words<'a, I>(words: I) -> impl Iterator<Item = Word<'a>>
where
    I: IntoIterator<Item = Word<'a>>,
{
    words.into_iter().flat_map(|word| {
        let mut prev = 0;
        let mut points = word.word.match_indices('-').map(|(i, _)| i + 1).collect::<Vec<_>>();
        points.push(word.word.len());
        let mut points = points.into_iter();
        std::iter::from_fn(move || {
            let at = points.next()?;
            let part = Word::from(&word.word[prev..at]);
            prev = at;
            (part.width > 0).then_some(part)
        })
    })
}

#[test]
fn splits_words_lazily() {
    let boxed: Box<dyn Iterator<Item = Word<'_>>> =
        Box::new(vec![Word::from("a-bc"), Word::from("def")].into_iter());
    let words = break_words(split_words(boxed), 2);
    let words: Vec<&str> = words.iter().map(|w| w.word).collect();
    assert_eq!(words, ["a-", "bc", "de", "f"]);
    let more = [1, 2].into_iter().chain(std::iter::from_fn({
        let mut n = 2;
        move || {
            n += 1;
            (n < 5).then_some(n)
        }
    }));
    assert_eq!(more.collect::<Vec<i32>>(), [1, 2, 3, 4]);
}

fn pair<T: Clone>(x: &T) -> (T, T) {
    (x.clone(), x.clone())
}

fn pairs<T: Clone>(xs: &[T]) -> Vec<(T, T)> {
    xs.iter().map(pair).collect()
}

#[test]
fn generic_code_clones() {
    let (mut a, b) = pair(&vec![1, 2]);
    a.push(3);
    assert_eq!((a.len(), b.len()), (3, 2));
    let mut both = pairs(&[vec![1]]);
    both[0].0.push(5);
    assert_eq!(both, [(vec![1, 5], vec![1])]);
    let (mut g, h) = pair(&Globs { globs: vec![] });
    g.globs.push("x".into());
    assert_eq!((g.globs.len(), h.globs.len()), (1, 0));
}
