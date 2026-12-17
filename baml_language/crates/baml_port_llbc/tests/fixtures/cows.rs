//! `match` on a `Cow`, whose arms do the same thing.
use std::borrow::Cow;

fn file_name<'a>(path: &Cow<'a, [u8]>) -> Option<Cow<'a, [u8]>> {
    if path.is_empty() {
        return None;
    }
    let last_slash = path.iter().rposition(|b| *b == b'/').map_or(0, |i| i + 1);
    let got = match *path {
        Cow::Borrowed(path) => Cow::Borrowed(&path[last_slash..]),
        Cow::Owned(ref path) => Cow::Owned(path[last_slash..].to_vec()),
    };
    if got == &b".."[..] {
        return None;
    }
    Some(got)
}

fn extension<'a>(name: &Cow<'a, [u8]>) -> Option<Cow<'a, [u8]>> {
    if name.is_empty() {
        return None;
    }
    let last_dot_at = match name.iter().rposition(|b| *b == b'.') {
        None => return None,
        Some(i) => i,
    };
    Some(match *name {
        Cow::Borrowed(name) => Cow::Borrowed(&name[last_dot_at..]),
        Cow::Owned(ref name) => Cow::Owned(name[last_dot_at..].to_vec()),
    })
}

fn text<'a>(name: Cow<'a, str>) -> Cow<'a, [u8]> {
    match name {
        Cow::Borrowed(x) => Cow::Borrowed(x.as_bytes()),
        Cow::Owned(x) => Cow::Owned(x.into_bytes()),
    }
}

#[test]
fn arms_that_agree() {
    let path = Cow::Borrowed(&b"a/b.c"[..]);
    let name = file_name(&path).unwrap();
    assert_eq!(&*name, b"b.c");
    assert_eq!(&*extension(&name).unwrap(), b".c");
    assert!(extension(&text("plain".into())).is_none());
    assert!(file_name(&text(String::from("a/..").into())).is_none());
    let owned: Cow<[u8]> = Cow::Owned(b"x/y".to_vec());
    assert_eq!(&*file_name(&owned).unwrap(), b"y");
    assert_eq!(owned.len(), 3);
}

/// Like `grep_printer::util::replace_controls`.
fn visible(bytes: &[u8]) -> Cow<'_, [u8]> {
    if !bytes.contains(&b'\n') {
        return Cow::Borrowed(bytes);
    }
    let mut out = vec![];
    for &b in bytes {
        out.push(if b == b'\n' { b'$' } else { b });
    }
    Cow::Owned(out)
}

fn visible_twice(bytes: &[u8]) -> Cow<'_, [u8]> {
    let first = visible(bytes);
    first
}

struct Shown<'a> {
    bytes: Cow<'a, [u8]>,
    changed: u32,
}

impl<'a> Shown<'a> {
    fn new(bytes: &'a [u8]) -> Shown<'a> {
        let mut shown = Shown {
            bytes: Cow::Borrowed(bytes),
            changed: 0,
        };
        match visible_twice(bytes) {
            Cow::Borrowed(_) => {}
            Cow::Owned(new) => {
                shown.bytes = Cow::Owned(new);
                shown.changed += 1;
            }
        }
        shown
    }
}

#[test]
fn arms_that_differ() {
    let same = Shown::new(b"ab");
    assert_eq!((&*same.bytes, same.changed), (&b"ab"[..], 0));
    let changed = Shown::new(b"a\nb");
    assert_eq!((&*changed.bytes, changed.changed), (&b"a$b"[..], 1));
    assert_eq!(visible(b"x\n").len(), 2);
    let made = if same.changed == 0 {
        Cow::Borrowed("lit")
    } else {
        Cow::Owned(String::from("own"))
    };
    let kind = match made {
        Cow::Borrowed(_) => 1,
        Cow::Owned(_) => 2,
    };
    assert_eq!(kind, 1);
}

/// Like `textwrap`'s lines, which grow only when they have to.
fn joined<'a>(words: &[&'a str], mark: &str) -> (String, bool) {
    let mut line: Cow<'a, str> = Cow::Borrowed(words[0]);
    for word in &words[1..] {
        line += *word;
    }
    if !mark.is_empty() {
        line.to_mut().push_str(mark);
    }
    let owned = match line {
        Cow::Borrowed(_) => false,
        Cow::Owned(_) => true,
    };
    (line.into_owned(), owned)
}

fn indented<'a>(lines: &[&'a str], indent: &str) -> Vec<Cow<'a, str>> {
    let mut out = vec![];
    for (i, line) in lines.iter().enumerate() {
        let mut result = if i > 0 && !indent.is_empty() {
            Cow::Owned(indent.to_owned())
        } else {
            Cow::from("")
        };
        result += *line;
        if i == 0 {
            result.to_mut().push_str("-");
        }
        out.push(result);
    }
    out
}

#[test]
fn grown_in_place() {
    assert_eq!(indented(&["a", "b", "c"], " "), ["a-", " b", " c"]);
    assert_eq!(joined(&["a"], ""), ("a".to_string(), false));
    assert_eq!(joined(&["a", ""], ""), ("a".to_string(), false));
    assert_eq!(joined(&["", "b"], ""), ("b".to_string(), false));
    assert_eq!(joined(&["", "b", "c"], ""), ("bc".to_string(), true));
    assert_eq!(joined(&["a", "b", ""], ""), ("ab".to_string(), true));
    assert_eq!(joined(&["a"], "-"), ("a-".to_string(), true));
}
