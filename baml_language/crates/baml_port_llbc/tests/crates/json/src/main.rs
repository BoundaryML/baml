//! JSON as ripgrep writes it: messages that borrow, through impls of
//! `Serialize` by hand, and a `json!` value.

use serde::ser::{Serialize, SerializeStruct, Serializer};
use serde_json::json;
use std::borrow::Cow;
use std::io::{self, Write};

enum Message<'a> {
    Begin(Begin<'a>),
    Match(Match<'a>),
}

impl<'a> Serialize for Message<'a> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut state = s.serialize_struct("Message", 2)?;
        match *self {
            Message::Begin(ref msg) => {
                state.serialize_field("type", &"begin")?;
                state.serialize_field("data", msg)?;
            }
            Message::Match(ref msg) => {
                state.serialize_field("type", &"match")?;
                state.serialize_field("data", msg)?;
            }
        }
        state.end()
    }
}

struct Begin<'a> {
    path: Option<&'a str>,
}

impl<'a> Serialize for Begin<'a> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut state = s.serialize_struct("Begin", 1)?;
        state.serialize_field("path", &self.path.map(|p| Data::new(p.as_bytes())))?;
        state.end()
    }
}

struct Match<'a> {
    lines: &'a [u8],
    number: Option<u64>,
    submatches: &'a [SubMatch<'a>],
}

impl<'a> Serialize for Match<'a> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut state = s.serialize_struct("Match", 3)?;
        state.serialize_field("lines", &Data::new(self.lines))?;
        state.serialize_field("line_number", &self.number)?;
        state.serialize_field("submatches", &self.submatches)?;
        state.end()
    }
}

struct SubMatch<'a> {
    text: &'a [u8],
    start: usize,
}

impl<'a> Serialize for SubMatch<'a> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut state = s.serialize_struct("SubMatch", 2)?;
        state.serialize_field("match", &Data::new(self.text))?;
        state.serialize_field("start", &self.start)?;
        state.end()
    }
}

enum Data<'a> {
    Text { text: Cow<'a, str> },
    Bytes { bytes: &'a [u8] },
}

impl<'a> Data<'a> {
    fn new(bytes: &[u8]) -> Data<'_> {
        match std::str::from_utf8(bytes) {
            Ok(text) => Data::Text {
                text: Cow::Borrowed(text),
            },
            Err(_) => Data::Bytes { bytes },
        }
    }
}

impl<'a> Serialize for Data<'a> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut state = s.serialize_struct("Data", 1)?;
        match *self {
            Data::Text { ref text } => state.serialize_field("text", text)?,
            Data::Bytes { bytes } => {
                let sum: usize = bytes.iter().map(|b| usize::from(*b)).sum();
                state.serialize_field("bytes", &sum.to_string())?;
            }
        }
        state.end()
    }
}

#[derive(Default)]
struct Stats {
    matches: u64,
    seconds: f64,
}

impl Serialize for Stats {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut state = s.serialize_struct("Stats", 2)?;
        state.serialize_field("matches", &self.matches)?;
        state.serialize_field("seconds", &format!("{:.3}", self.seconds))?;
        state.end()
    }
}

/// A writer that counts, which a printer holds.
struct Counted<W> {
    inner: W,
    count: usize,
}

impl<W: Write> Write for Counted<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.count += n;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

struct Printer<W> {
    wtr: Counted<W>,
    pretty: bool,
}

impl<W: Write> Printer<W> {
    fn new(inner: W, pretty: bool) -> Printer<W> {
        let wtr = Counted { inner, count: 0 };
        Printer { wtr, pretty }
    }

    fn message(&mut self, message: &Message<'_>) -> io::Result<()> {
        if self.pretty {
            serde_json::to_writer_pretty(&mut self.wtr, message)?;
        } else {
            serde_json::to_writer(&mut self.wtr, message)?;
        }
        self.wtr.write_all(b"\n")
    }
}

fn messages<W: Write>(printer: &mut Printer<W>) -> io::Result<usize> {
    printer.message(&Message::Begin(Begin {
        path: Some("a \"file\"\t\u{1}"),
    }))?;
    printer.message(&Message::Begin(Begin { path: None }))?;
    let line: &[u8] = b"one two\n";
    let submatches = [
        SubMatch {
            text: &line[4..7],
            start: 4,
        },
        SubMatch {
            text: b"\xff\x01",
            start: 7,
        },
    ];
    printer.message(&Message::Match(Match {
        lines: line,
        number: Some(12),
        submatches: &submatches,
    }))?;
    printer.message(&Message::Match(Match {
        lines: line,
        number: None,
        submatches: &[],
    }))?;
    Ok(printer.wtr.count)
}

fn summary<W: Write>(stats: &Stats, mut wtr: W) -> io::Result<()> {
    serde_json::to_writer(
        &mut wtr,
        &json!({
            "type": "summary",
            "data": {
                "stats": stats,
                "elapsed": { "secs": 3u64, "nanos": 5u32, "human": format!("{:0.6}s", 1.5) },
                "list": [1, true, null, -4],
            }
        }),
    )?;
    write!(wtr, "\n")
}

fn main() {
    let mut out = vec![];
    let count = messages(&mut Printer::new(&mut out, false)).unwrap();
    println!("{count} {}", String::from_utf8(out).unwrap());
    messages(&mut Printer::new(io::stdout(), true)).unwrap();
    let stats = Stats {
        matches: 7,
        seconds: 0.25,
    };
    summary(&stats, io::stdout()).unwrap();
    let mut out = vec![];
    summary(&Stats::default(), &mut out).unwrap();
    println!("{:?}", String::from_utf8_lossy(&out));
}
