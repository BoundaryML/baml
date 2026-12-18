//! Functions that stay in Rust and take or return structs that borrow.

use std::borrow::Cow;
use std::io::{Cursor, Seek, SeekFrom};
use std::path::Path;

/// Like `regex_automata::Input`.
#[derive(Clone, Debug)]
struct Input<'h> {
    haystack: &'h [u8],
    start: usize,
    name: Option<&'h str>,
}

impl<'h> Input<'h> {
    fn new(haystack: &'h [u8]) -> Input<'h> {
        Input {
            haystack,
            start: 0,
            name: None,
        }
    }

    fn from(mut self, start: usize) -> Input<'h> {
        self.start = start;
        self
    }
}

#[derive(Debug)]
enum Piece<'a> {
    Text(&'a str),
    File { path: &'a Path, sizes: &'a [u32] },
    Pair(Box<Piece<'a>>, Box<Piece<'a>>),
    Nothing,
}

fn find(input: &Input<'_>, byte: u8) -> Option<usize> {
    let at = Cursor::new(input.haystack)
        .seek(SeekFrom::Start(input.start as u64))
        .ok()?;
    let at = at as usize;
    let found = input.haystack[at..].iter().position(|b| *b == byte)?;
    Some(at + found + input.name.map_or(0, str::len) * 100)
}

fn rest<'h>(input: Input<'h>, by: i64) -> Input<'h> {
    let start = Cursor::new(input.haystack).seek(SeekFrom::Current(by));
    Input {
        start: start.map_or(input.start, |s| s as usize),
        name: Some("rest"),
        ..input
    }
}

/// Like `regex_syntax::unicode::SimpleCaseFolder`.
struct Folder {
    table: &'static [(char, &'static [char])],
    last: Cursor<Option<char>>,
}

impl Folder {
    fn mapping(&mut self, c: char) -> &'static [char] {
        if self.last.get_ref().is_some_and(|last| last >= c) {
            return &[];
        }
        *self.last.get_mut() = Some(c);
        let found = self.table.iter().find(|(from, _)| *from == c);
        found.map_or(&[], |(_, to)| to)
    }
}

fn widest(of: &[char], least: char) -> Option<char> {
    let at = Cursor::new(of).position() as usize;
    of[at..].iter().copied().filter(|c| *c >= least).max()
}

fn measure(piece: &Piece<'_>, names: &[&str]) -> u64 {
    let of = match piece {
        Piece::Text(t) => t.len() as u64,
        Piece::File { path, sizes } => {
            path.components().count() as u64 + sizes.iter().map(|n| u64::from(*n)).sum::<u64>()
        }
        Piece::Pair(a, b) => measure(a, names) * 10 + measure(b, names),
        Piece::Nothing => 0,
    };
    let names: u64 = names.iter().map(|n| n.len() as u64).sum();
    Cursor::new(b"").seek(SeekFrom::Start(of)).unwrap_or(0) + names
}

fn swapped(piece: Piece<'_>) -> Piece<'_> {
    match (piece, Cursor::new(b"").stream_position()) {
        (Piece::Pair(a, b), Ok(0)) => Piece::Pair(b, a),
        (other, _) => other,
    }
}

/// A `Cow` kept in a struct: BAML has its text, not whether it is owned.
struct Named<'a> {
    name: Cow<'a, str>,
}

fn stored<'a>(n: &Named<'a>) -> Cow<'a, str> {
    n.name.clone()
}

/// Stays in Rust, as what it matches on is no value BAML has.
fn is_owned(text: &str, owned: bool) -> bool {
    let name = if owned {
        Cow::Owned(text.to_string())
    } else {
        Cow::Borrowed(text)
    };
    match stored(&Named { name }) {
        Cow::Owned(_) => true,
        Cow::Borrowed(_) => false,
    }
}

/// Stays in Rust for the same reason, with texts it borrows through other
/// borrows: each arrives borrowed for as long as the call.
fn longer(text: &&&str, than: &&str) -> bool {
    match stored(&Named { name: Cow::Borrowed(**text) }) {
        Cow::Borrowed(text) => text.len() > than.len(),
        Cow::Owned(_) => false,
    }
}

fn main() {
    let word = "four";
    println!("{} {}", longer(&&word, &"one"), longer(&&"a", &word));
    // Only an owned one: a `Cow` crosses into Rust as text, which is owned.
    println!("{}", is_owned("a", true));
    let text = b"a;bb;c".to_vec();
    let input = Input::new(&text);
    println!("{:?} {:?}", find(&input, b';'), find(&input, b'x'));
    let later = input.clone().from(2);
    println!("{:?} {}", find(&later, b';'), later.start);
    let rest = rest(later, 3);
    println!("{rest:?} {:?}", find(&rest, b';'));
    let sizes = [1, 2, 3];
    let pair = Piece::Pair(
        Box::new(Piece::Text("four")),
        Box::new(Piece::File {
            path: Path::new("a/b"),
            sizes: &sizes,
        }),
    );
    println!("{}", measure(&pair, &["x", "yz"]));
    let pair = swapped(pair);
    println!("{pair:?} {}", measure(&pair, &[]));
    println!("{:?}", swapped(Piece::Nothing));
    let mut folder = Folder {
        table: &[('k', &['K', '\u{212a}']), ('s', &['S'])],
        last: Cursor::new(None),
    };
    for c in ['a', 'k', 's', 'k'] {
        println!("{c} {:?}", folder.mapping(c));
    }
    println!("{:?} {:?}", widest(&['a', '\u{e9}', 'b'], 'b'), widest(&[], 'a'));
}
