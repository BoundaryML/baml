//! Enums that implement a trait, for type parameters bounded by it.
use std::io::{self, Write};

trait Paint: Write {
    fn paint(&mut self, color: &str) -> io::Result<()>;
    fn colored(&self) -> bool;
}

struct Plain<W>(W);
struct Ansi<W>(W);

impl<W: Write> Write for Plain<W> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl<W: Write> Write for Ansi<W> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl<W: Write> Paint for Plain<W> {
    fn paint(&mut self, _: &str) -> io::Result<()> {
        Ok(())
    }
    fn colored(&self) -> bool {
        false
    }
}

impl<W: Write> Paint for Ansi<W> {
    fn paint(&mut self, color: &str) -> io::Result<()> {
        self.0.write_all(color.as_bytes())
    }
    fn colored(&self) -> bool {
        true
    }
}

enum Inner<W> {
    Plain(Plain<W>),
    Ansi(Ansi<W>),
}

impl<W: Write> Write for Inner<W> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        match *self {
            Inner::Plain(ref mut w) => w.write(b),
            Inner::Ansi(ref mut w) => w.write(b),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match *self {
            Inner::Plain(ref mut w) => w.flush(),
            Inner::Ansi(ref mut w) => w.flush(),
        }
    }
}

impl<W: Write> Paint for Inner<W> {
    fn paint(&mut self, color: &str) -> io::Result<()> {
        match *self {
            Inner::Plain(ref mut w) => w.paint(color),
            Inner::Ansi(ref mut w) => w.paint(color),
        }
    }
    fn colored(&self) -> bool {
        match *self {
            Inner::Plain(ref w) => w.colored(),
            Inner::Ansi(ref w) => w.colored(),
        }
    }
}

struct Lossy<W> {
    wtr: W,
    painted: u32,
}

impl<W: Paint> Lossy<W> {
    fn paint(&mut self, color: &str) -> io::Result<()> {
        if self.wtr.colored() {
            self.painted += 1;
        }
        self.wtr.paint(color)
    }
    fn line(&mut self, text: &str) -> io::Result<()> {
        self.wtr.write_all(text.as_bytes())
    }
}

fn finish<W>(inner: Inner<W>) -> W {
    match inner {
        Inner::Plain(w) => w.0,
        Inner::Ansi(w) => w.0,
    }
}

#[test]
fn a_union_for_a_bounded_parameter() {
    let mut ansi = Lossy { wtr: Inner::Ansi(Ansi(vec![])), painted: 0 };
    ansi.paint("<red>").unwrap();
    ansi.line("a").unwrap();
    assert_eq!(ansi.painted, 1);
    assert_eq!(finish(ansi.wtr), b"<red>a");
    let mut plain = Lossy { wtr: Inner::Plain(Plain(vec![])), painted: 0 };
    plain.paint("<red>").unwrap();
    plain.line("a").unwrap();
    assert_eq!(plain.painted, 0);
    assert_eq!(finish(plain.wtr), b"a");
}

impl<W: Paint> Write for Lossy<W> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.wtr.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.wtr.flush()
    }
}

/// Not generic, and calls the trait's methods through an impl that is.
struct Stream {
    wtr: Lossy<Inner<Vec<u8>>>,
}

impl Write for Stream {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.wtr.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.wtr.flush()
    }
}

#[test]
fn a_union_for_an_impls_parameter() {
    let mut stream = Stream {
        wtr: Lossy { wtr: Inner::Plain(Plain(vec![])), painted: 0 },
    };
    write!(stream, "{}-{}", 1, 2).unwrap();
    stream.flush().unwrap();
    assert_eq!(finish(stream.wtr.wtr), b"1-2");
}

#[derive(Clone, Debug, PartialEq)]
enum Named {
    Letter(char),
    Value { name: String, value: String },
}

/// Each branch gives a tuple with another variant.
fn named(text: &str) -> (usize, Named) {
    let (start, kind) = if text.starts_with('{') {
        let inner = text.trim_matches(|c| c == '{' || c == '}');
        if let Some(i) = inner.find('=') {
            (1, Named::Value { name: inner[..i].to_string(), value: inner[i + 1..].to_string() })
        } else {
            (2, Named::Value { name: inner.to_string(), value: String::new() })
        }
    } else {
        (0, Named::Letter(text.chars().next().unwrap()))
    };
    (start + 1, kind)
}

#[test]
fn tuples_of_variants() {
    assert_eq!(named("N"), (1, Named::Letter('N')));
    let value = |name: &str, value: &str| Named::Value { name: name.into(), value: value.into() };
    assert_eq!(named("{a=b}"), (2, value("a", "b")));
    assert_eq!(named("{ab}"), (3, value("ab", "")));
}
