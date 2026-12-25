//! Stands for the crates `--leaf` keeps in Rust.

/// Like `encoding_rs::Encoding`: equal only to itself, and only ever seen as
/// a reference to one of the statics.
#[derive(Debug)]
pub struct Encoding {
    name: &'static str,
    width: usize,
}

impl PartialEq for Encoding {
    fn eq(&self, other: &Encoding) -> bool {
        std::ptr::eq(self, other)
    }
}

static WIDE_INIT: Encoding = Encoding {
    name: "wide",
    width: 2,
};
static NARROW_INIT: Encoding = Encoding {
    name: "narrow",
    width: 1,
};
pub static WIDE: &Encoding = &WIDE_INIT;
pub static NARROW: &Encoding = &NARROW_INIT;

impl Encoding {
    pub fn for_label(label: &str) -> Option<&'static Encoding> {
        [WIDE, NARROW].into_iter().find(|e| e.name == label)
    }

    pub fn for_bom(bytes: &[u8]) -> Option<(&'static Encoding, usize)> {
        match bytes {
            [0xff, 0xfe, ..] => Some((WIDE, 2)),
            [0xef, ..] => Some((NARROW, 1)),
            _ => None,
        }
    }

    pub fn name(&'static self) -> &'static str {
        self.name
    }

    pub fn new_decoder(&'static self) -> Decoder {
        Decoder {
            encoding: self,
            units: 0,
        }
    }
}

pub struct Decoder {
    encoding: &'static Encoding,
    units: usize,
}

impl Decoder {
    pub fn decode(&mut self, bytes: &[u8]) -> usize {
        self.units += bytes.len() / self.encoding.width;
        self.units
    }

    pub fn encoding(&self) -> &'static Encoding {
        self.encoding
    }
}

/// Like `regex_automata::Input`.
#[derive(Clone)]
pub struct Input<'h> {
    haystack: &'h [u8],
    from: usize,
    earliest: bool,
}

impl<'h> Input<'h> {
    pub fn new<H: ?Sized + AsRef<[u8]>>(haystack: &'h H) -> Input<'h> {
        Input {
            haystack: haystack.as_ref(),
            from: 0,
            earliest: false,
        }
    }

    pub fn from(mut self, from: usize) -> Input<'h> {
        self.from = from;
        self
    }
}

/// A handle that others can read as bytes.
pub struct Needle {
    bytes: std::cell::UnsafeCell<Vec<u8>>,
}

unsafe impl Sync for Needle {}

impl Needle {
    pub fn new(text: &str) -> Needle {
        Needle {
            bytes: std::cell::UnsafeCell::new(text.into()),
        }
    }
}

impl AsRef<[u8]> for Needle {
    fn as_ref(&self) -> &[u8] {
        unsafe { &*self.bytes.get() }
    }
}

pub struct Finder {
    table: std::cell::UnsafeCell<[bool; 256]>,
}

unsafe impl Sync for Finder {}

impl Finder {
    pub fn new(any_of: &[u8]) -> Finder {
        let mut table = [false; 256];
        for b in any_of {
            table[usize::from(*b)] = true;
        }
        Finder {
            table: std::cell::UnsafeCell::new(table),
        }
    }

    pub fn find(&self, input: &Input<'_>) -> Option<usize> {
        let table = unsafe { &*self.table.get() };
        (input.from..input.haystack.len()).find(|i| table[usize::from(input.haystack[*i])])
    }

    pub fn find_iter<'h>(&self, haystack: &'h [u8]) -> Found<'_, 'h> {
        Found {
            finder: self,
            input: Input::new(haystack),
        }
    }
}

/// Like `memchr::Memchr`.
#[derive(Clone)]
pub struct Found<'f, 'h> {
    finder: &'f Finder,
    input: Input<'h>,
}

impl<'h> Iterator for Found<'_, 'h> {
    type Item = (usize, &'h [u8]);

    fn next(&mut self) -> Option<(usize, &'h [u8])> {
        let at = self.finder.find(&self.input)?;
        self.input.from = at + 1;
        Some((at, &self.input.haystack[at..]))
    }
}

/// A plain value, whose text only this crate knows.
#[derive(Clone, Debug)]
pub struct BadPattern {
    pub pattern: String,
    pub at: usize,
}

impl std::fmt::Display for BadPattern {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        Marked(&mut self.pattern.chars(), self.at).fmt(f)
    }
}

struct Marked<'a, 'p>(&'a mut std::str::Chars<'p>, usize);

impl Marked<'_, '_> {
    fn fmt(&mut self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for c in self.0.by_ref() {
            write!(f, "{c}")?;
        }
        write!(f, "\n{}^ unclosed", " ".repeat(self.1))
    }
}

impl std::error::Error for BadPattern {}

pub fn check(pattern: &str) -> Result<usize, BadPattern> {
    match (pattern.rfind('('), pattern.rfind(')')) {
        (Some(at), end) if end.is_none_or(|end| end < at) => Err(BadPattern {
            pattern: pattern.to_owned(),
            at,
        }),
        _ => Ok(pattern.len()),
    }
}

/// Like `url::ParseError` where its crate stays in Rust: an error that is
/// `Copy`, so what a `?` breaks with is copied, and a handle, which only
/// this crate can make a copy of.
#[derive(Clone, Copy, Debug)]
pub struct BadWidth {
    nearest: *const Encoding,
    first: Option<u8>,
}

// SAFETY: the statics it points to are never written.
unsafe impl Send for BadWidth {}
unsafe impl Sync for BadWidth {}

impl std::fmt::Display for BadWidth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // SAFETY: `nearest` is one of the statics.
        let nearest = unsafe { &*self.nearest };
        match self.first {
            None => write!(f, "no label"),
            Some(first) => write!(f, "no width for {}.., try {}", first as char, nearest.name),
        }
    }
}

impl std::error::Error for BadWidth {}

/// Reads through a raw pointer, which keeps it in Rust.
pub fn latest<T>(seen: Vec<T>) -> Option<T> {
    let last: *const T = seen.last()?;
    let at = seen.len() - 1;
    seen.into_iter().nth(at).filter(|v| std::ptr::eq(v, last) || at > 0)
}

pub fn width(label: &str) -> Result<usize, BadWidth> {
    match Encoding::for_label(label) {
        Some(e) => Ok(e.width),
        None => Err(BadWidth {
            nearest: NARROW,
            first: label.as_bytes().first().copied(),
        }),
    }
}

/// Like clap's `IntoResettable`: what has it inside an `Option` is a
/// borrow for the whole program, which the impl alone says.
pub trait IntoHelp {
    fn into_help(self) -> Option<&'static str>;
}

impl IntoHelp for Option<&'static str> {
    fn into_help(self) -> Option<&'static str> {
        self
    }
}

pub fn help_len(help: impl IntoHelp) -> usize {
    help.into_help().map_or(0, str::len)
}

pub trait Unit {
    const BYTES: usize;
}

impl Unit for u8 {
    const BYTES: usize = 1;
}

impl Unit for u16 {
    const BYTES: usize = 2;
}

/// Nothing a call gives or gets says what `T` is.
pub fn units<T: Unit>(bytes: usize) -> usize {
    std::hint::black_box(bytes) / T::BYTES
}

/// Gives a type that no other code can name.
pub fn shown(width: usize) -> impl std::fmt::Display {
    format!("width {width}")
}
