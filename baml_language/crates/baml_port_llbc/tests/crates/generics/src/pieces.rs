//! Copies whose types tell what a conversion or an iterator does.

/// Text kept as its bytes, with the order its parts were joined in.
#[derive(Debug, PartialEq)]
pub struct Piece(Box<[u8]>);

impl Piece {
    pub fn new<B: Into<Box<[u8]>>>(bytes: B) -> Piece {
        Piece(bytes.into())
    }
}

/// Joins what `it` gives from its first or its last item, up to a failure.
pub fn join<I>(reverse: bool, mut it: I) -> Result<Piece, String>
where
    I: DoubleEndedIterator<Item = Result<Piece, String>>,
{
    let mut joined = vec![];
    loop {
        let next = if reverse { it.next_back() } else { it.next() };
        match next {
            Some(piece) => joined.extend_from_slice(&piece?.0),
            None => return Ok(Piece::new(joined)),
        }
    }
}

pub fn check() {
    assert_eq!(Piece::new([7u8, 8]), Piece::new(vec![7u8, 8]));
    let words = ["ab", "c"];
    let piece = |w: &&str| Ok(Piece::new(w.as_bytes()));
    let joined = join(false, words.iter().map(piece));
    assert_eq!(joined, Ok(Piece::new(&b"abc"[..])));
    let joined = join(true, words.iter().map(piece));
    assert_eq!(joined, Ok(Piece::new(&b"cab"[..])));
    let digits = [1u8, 2, 0];
    let fails = |d: &u8| match d {
        0 => Err("zero".to_string()),
        d => Ok(Piece::new([*d])),
    };
    assert_eq!(join(true, digits.iter().map(fails)), Err("zero".to_string()));
    assert_eq!(join(false, digits[..2].iter().map(fails)), Ok(Piece::new([1, 2])));
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Span {
    start: usize,
    end: usize,
}

impl From<std::ops::Range<usize>> for Span {
    fn from(r: std::ops::Range<usize>) -> Span {
        Span { start: r.start, end: r.end }
    }
}

#[derive(Debug, PartialEq)]
pub struct Found {
    by: &'static str,
    span: Span,
}

impl Found {
    fn new<S: Into<Span>>(by: &'static str, span: S) -> Found {
        Found { by, span: span.into() }
    }
}

trait Finder {
    const NAME: &'static str;
    fn find(&self, text: &str) -> Option<Span>;
}

struct Letter(char);

impl Finder for Letter {
    const NAME: &'static str = "letter";
    fn find(&self, text: &str) -> Option<Span> {
        let start = text.find(self.0)?;
        Some(Span { start, end: start + self.0.len_utf8() })
    }
}

struct All;

impl Finder for All {
    const NAME: &'static str = "all";
    fn find(&self, text: &str) -> Option<Span> {
        (!text.is_empty()).then(|| Span::from(0..text.len()))
    }
}

/// A search only known by its methods.
trait Search {
    fn first(&self, text: &str) -> Option<Found>;
    fn whole(&self, text: &str) -> Found;
}

/// Its methods stay generic, but name one use each of `Found::new`.
struct By<F>(F);

impl<F: Finder> Search for By<F> {
    fn first(&self, text: &str) -> Option<Found> {
        self.0.find(text).map(|span| Found::new(F::NAME, span))
    }
    fn whole(&self, text: &str) -> Found {
        Found::new(F::NAME, 0..text.len())
    }
}

pub fn check_searches() {
    let searches: [std::sync::Arc<dyn Search>; 2] =
        [std::sync::Arc::new(By(Letter('b'))), std::sync::Arc::new(By(All))];
    let found: Vec<_> = searches.iter().map(|s| s.first("abc")).collect();
    let letter = Found { by: "letter", span: Span { start: 1, end: 2 } };
    let all = Found { by: "all", span: Span { start: 0, end: 3 } };
    assert_eq!(found, [Some(letter), Some(all)]);
    assert_eq!(searches[0].whole("ab"), Found::new("letter", 0..2));
    assert_eq!(searches[1].first(""), None);
}
