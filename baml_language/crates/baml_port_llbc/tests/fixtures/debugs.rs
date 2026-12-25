//! `{:?}` of local types.
use std::fmt;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
enum SearchMode {
    Standard,
    Count,
}

#[derive(Clone, Debug)]
enum Mode {
    Search(SearchMode),
    Types,
    Limited { before: usize, after: usize },
}

#[derive(Debug)]
struct Pair(u32, Mode);

#[derive(Debug)]
struct Args {
    mode: Mode,
    sep: Option<char>,
    paths: Vec<PathBuf>,
    pair: Pair,
    named: (u32, &'static str),
    boxed: Box<SearchMode>,
    last: bool,
}

#[derive(Debug)]
struct Empty;

struct Byte(u8);

impl fmt::Debug for Byte {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0 == b' ' {
            return write!(f, "' '");
        }
        write!(f, "b{}", self.0)
    }
}

#[test]
fn prints_local_types() {
    let mode = Mode::Search(SearchMode::Standard);
    assert_eq!(format!("{:?}", mode), "Search(Standard)");
    assert_eq!(format!("{:?}|{:?}", Mode::Types, Empty), "Types|Empty");
    let args = Args {
        mode,
        sep: Some('\''),
        paths: vec!["a b".into()],
        pair: Pair(3, Mode::Limited { before: 1, after: 2 }),
        named: (7, "x"),
        boxed: Box::new(SearchMode::Count),
        last: true,
    };
    assert_eq!(
        format!("{:?}", args),
        "Args { mode: Search(Standard), sep: Some('\\''), paths: [\"a b\"], \
         pair: Pair(3, Limited { before: 1, after: 2 }), named: (7, \"x\"), boxed: Count, last: true }"
    );
}

#[test]
fn prints_by_hand() {
    assert_eq!(format!("{:?} {:?}", Byte(b' '), Byte(3)), "' ' b3");
    assert_eq!(format!("{:?}", vec![Byte(1), Byte(2)]), "[b1, b2]");
}

#[derive(Debug, Clone)]
enum Match<T> {
    None,
    Ignore(T),
    Both { first: T, rest: Vec<T> },
}

#[derive(Debug, Clone, Copy)]
struct Two<A, B>(A, B);

#[derive(Debug)]
struct Labelled<T> {
    name: String,
    of: Option<T>,
}

#[test]
fn generic_types() {
    let none: Match<u8> = Match::None;
    assert_eq!(format!("{none:?} {:?}", Match::Ignore("a")), "None Ignore(\"a\")");
    let both = Match::Both { first: Two(1, 'b'), rest: vec![Two(2, 'c')] };
    assert_eq!(format!("{both:?}"), "Both { first: Two(1, 'b'), rest: [Two(2, 'c')] }");
    let label = Labelled { name: "x".into(), of: Some(Byte(b'q')) };
    assert_eq!(format!("{label:?}"), "Labelled { name: \"x\", of: Some(b113) }");
}

struct Seq(Option<Vec<Byte>>);

impl std::fmt::Debug for Seq {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Seq")?;
        match self.0.as_ref() {
            Some(bytes) => f.debug_list().entries(bytes.iter()).entry(&"end").finish(),
            None => f.debug_list().finish(),
        }
    }
}

#[test]
fn lists_by_hand() {
    let seq = Seq(Some(vec![Byte(1), Byte(b'x')]));
    assert_eq!(format!("{seq:?} {:?}", Seq(None)), "Seq[b1, b120, \"end\"] Seq[]");
}

#[test]
fn debug_of_characters_that_do_not_show() {
    assert_eq!(format!("{:?}", '\u{301}'), "'\\u{301}'");
    assert_eq!(format!("{:?}", "e\u{301}"), "\"e\u{301}\"");
    assert_eq!(format!("{:?}", "\u{301}e"), "\"\\u{301}e\"");
    assert_eq!(format!("{:?}", "\u{200b}\u{a0} \u{4e16}"), "\"\\u{200b}\\u{a0} \u{4e16}\"");
    assert_eq!(format!("{:?}", "\"\u{e000}\""), "\"\\\"\\u{e000}\\\"\"");
}
