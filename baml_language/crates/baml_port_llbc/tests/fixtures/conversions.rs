//! Conversions through a trait run the impl they resolve to.

use std::ffi::OsStr;

#[derive(Clone, Debug, PartialEq)]
pub struct Text {
    bytes: Vec<u8>,
}
impl From<Vec<u8>> for Text {
    fn from(bytes: Vec<u8>) -> Text {
        Text { bytes }
    }
}
impl From<u8> for Text {
    fn from(b: u8) -> Text {
        Text { bytes: vec![b, b] }
    }
}
#[derive(Debug, PartialEq)]
pub struct Even(u32);
impl TryFrom<u32> for Even {
    type Error = String;
    fn try_from(n: u32) -> Result<Even, String> {
        if n % 2 == 0 {
            Ok(Even(n))
        } else {
            Err(format!("{n} is odd"))
        }
    }
}
pub enum Word {
    Short(String),
    Long(String),
}
impl<'a> From<&'a str> for Word {
    fn from(s: &'a str) -> Word {
        if s.len() < 3 {
            Word::Short(s.to_string())
        } else {
            Word::Long(s.to_string())
        }
    }
}
struct Wrap<T>(T);
impl<T> From<T> for Wrap<T> {
    fn from(t: T) -> Wrap<T> {
        Wrap(t)
    }
}
fn optional(b: Option<Vec<u8>>) -> Option<Text> {
    b.map(|b| b.into())
}
fn pathwise(b: Option<Vec<u8>>) -> Option<Text> {
    b.map(Into::into)
}
#[test]
fn converts() {
    let t: Text = vec![1u8, 2].into();
    assert_eq!(t.bytes, vec![1, 2]);
    let t: Text = 7u8.into();
    assert_eq!(t.bytes, vec![7, 7]);
    assert_eq!(optional(Some(vec![3])), Some(Text { bytes: vec![3] }));
    assert_eq!(optional(None), None);
    assert_eq!(pathwise(Some(vec![3])), Some(Text { bytes: vec![3] }));
    let w: Word = "ab".into();
    assert!(matches!(w, Word::Short(s) if s == "ab"));
    let w: Word = "h\u{e9}".into();
    assert!(matches!(w, Word::Long(s) if s == "h\u{e9}"));
    let w: Wrap<i32> = 4.into();
    assert_eq!(w.0, 4);
    let same: Text = t.into();
    assert_eq!(same.bytes.len(), 2);
    let n: u64 = 7u8.into();
    assert_eq!(n, 7);
    let s: String = "x".into();
    assert_eq!(s, "x");
    let p: std::path::PathBuf = "x/y".into();
    assert_eq!(p.to_str(), Some("x/y"));
}
#[test]
fn tries() {
    let e: Result<Even, String> = 4u32.try_into();
    assert_eq!(e, Ok(Even(4)));
    let e: Result<Even, String> = 5u32.try_into();
    assert_eq!(e, Err("5 is odd".to_string()));
    let n: Result<u8, _> = 300u32.try_into();
    assert!(n.is_err());
    let n: Result<u64, _> = 300u32.try_into();
    assert_eq!(n.unwrap(), 300);
}
#[derive(Debug, PartialEq)]
enum Size {
    Small,
    Big(u64),
}
impl std::str::FromStr for Size {
    type Err = String;
    fn from_str(s: &str) -> Result<Size, String> {
        if s == "small" {
            return Ok(Size::Small);
        }
        let n = s.parse::<u64>().map_err(|e| e.to_string())?;
        Ok(Size::Big(n))
    }
}
#[test]
fn parses() {
    assert_eq!("small".parse::<Size>().unwrap(), Size::Small);
    let n: Result<Size, _> = "+18446744073709551615".parse();
    assert_eq!(n.unwrap(), Size::Big(u64::MAX));
    assert_eq!(
        "".parse::<Size>(),
        Err("cannot parse integer from empty string".to_string())
    );
    assert_eq!(
        "-1".parse::<Size>(),
        Err("invalid digit found in string".to_string())
    );
    assert_eq!("-1".parse::<i8>().unwrap(), -1);
    assert!("128".parse::<i8>().is_err());
}
fn byte(c: char) -> Option<u8> {
    u8::try_from(c).ok()
}
#[test]
fn bytes_of_chars() {
    assert_eq!(
        (byte('a'), byte('\u{0}'), byte('\u{ff}'), byte('\u{100}')),
        (Some(97), Some(0), Some(255), None)
    );
    assert_eq!(
        u8::try_from('\u{20ac}').unwrap_err().to_string(),
        "unicode code point out of range"
    );
    assert!('\u{7f}'.is_ascii() && !'\u{80}'.is_ascii());
    let r: Result<i32, String> = Ok(2);
    assert_eq!(r.map_or(7, |n| n * 3), 6);
    let r: Result<i32, String> = Err("x".to_string());
    assert_eq!(r.map_or(7, |n| n * 3), 7);
}

struct Separator(Option<Text>);

impl Separator {
    fn new(os: &OsStr) -> Result<Separator, String> {
        let Some(string) = os.to_str() else {
            return Err("separator must be valid UTF-8".to_string());
        };
        Ok(Separator(Some(string.as_bytes().to_vec().into())))
    }
    fn into_bytes(self) -> Option<Vec<u8>> {
        self.0.map(|text| text.bytes)
    }
}

#[test]
fn converts_a_field() {
    let sep = Separator::new(OsStr::new("ab")).unwrap();
    assert_eq!(sep.into_bytes(), Some(vec![97, 98]));
    assert_eq!(Separator(None).into_bytes(), None);
}

/// Like `textwrap`'s options, which a width or other options give.
struct Layout<'a> {
    width: usize,
    indent: &'a str,
}

impl<'a> From<&'a Layout<'a>> for Layout<'a> {
    fn from(of: &'a Layout<'a>) -> Self {
        Layout { width: of.width, indent: of.indent }
    }
}

impl From<usize> for Layout<'_> {
    fn from(width: usize) -> Self {
        Layout { width, indent: "" }
    }
}

#[test]
fn into_options() {
    let layout: Layout = 3.into();
    assert_eq!((layout.width, layout.indent), (3, ""));
    let layout: Layout = Layout { width: 2, indent: "> " }.into();
    let again: Layout = (&layout).into();
    assert_eq!((again.width, again.indent), (2, "> "));
}
