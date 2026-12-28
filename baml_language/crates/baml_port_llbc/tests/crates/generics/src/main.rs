//! Generic functions BAML can't have as they are: some statements need Rust,
//! or a type argument has its trait from an impl for a type parameter. Each
//! use gets a copy, which runs as BAML.

mod ids;
mod intervals;
mod pieces;
mod projections;
mod ranges;
mod visitors;

use std::fmt;
use std::io::{BufRead, Cursor, Read, Write};

/// Where a worker prints: each is only known to Rust.
trait Sink: Write {
    fn label(&self) -> &'static str;
    fn written(&self) -> usize;
}

struct Memory {
    inner: Cursor<Vec<u8>>,
}

impl Write for Memory {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.inner.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

impl Sink for Memory {
    fn label(&self) -> &'static str {
        "memory"
    }
    fn written(&self) -> usize {
        self.inner.position() as usize
    }
}

struct Counter {
    bytes: usize,
    scratch: Cursor<Vec<u8>>,
}

impl Write for Counter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.bytes += buf.len();
        self.scratch.set_position(0);
        self.scratch.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Sink for Counter {
    fn label(&self) -> &'static str {
        "counter"
    }
    fn written(&self) -> usize {
        self.bytes
    }
}

struct Worker<W> {
    input: Cursor<Vec<u8>>,
    sink: W,
    matched: usize,
}

impl<W: Sink> Worker<W> {
    fn new(text: &str, sink: W) -> Worker<W> {
        Worker {
            input: Cursor::new(text.as_bytes().to_vec()),
            sink,
            matched: 0,
        }
    }

    /// Reads and prints in Rust, and decides in BAML.
    fn search(&mut self, what: &str) -> std::io::Result<usize> {
        let mut seen = 0;
        loop {
            let mut line = String::new();
            let read = self.input.read_line(&mut line)?;
            if read == 0 {
                break;
            }
            seen += 1;
            if line.contains(what) {
                self.matched += 1;
                write!(self.sink, "{seen}:{line}")?;
            }
        }
        Ok(seen)
    }

    /// Closures within closures, which name those around them.
    fn tally(&mut self, words: &[&str]) -> std::io::Result<Vec<usize>> {
        let mut text = String::new();
        self.input.read_to_string(&mut text)?;
        let count = |word: &str| text.lines().filter(|line| line.contains(word)).count();
        let longer = |least: usize| {
            let long = |word: &&&str| word.len() > least;
            words
                .iter()
                .filter(long)
                .map(|word| count(word))
                .sum::<usize>()
        };
        Ok(vec![count("hay"), longer(1), longer(4)])
    }

    fn report(&self) -> String {
        format!(
            "{}: {} matched, {} bytes",
            self.sink.label(),
            self.matched,
            self.sink.written()
        )
    }
}

#[derive(Debug)]
enum Outcome<T> {
    Special(u8),
    Ok(T),
    Err(String),
}

impl<T> Outcome<T> {
    fn and_then<U>(self, mut then: impl FnMut(T) -> Outcome<U>) -> Outcome<U> {
        match self {
            Outcome::Special(mode) => Outcome::Special(mode),
            Outcome::Ok(t) => then(t),
            Outcome::Err(err) => Outcome::Err(err),
        }
    }
}

struct NotANumber(String);

impl fmt::Display for NotANumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} is not a number", self.0)
    }
}

trait Explain {
    fn explain(self, what: &str) -> String;
}

impl<E: fmt::Display> Explain for E {
    fn explain(self, what: &str) -> String {
        format!("{what}: {self}")
    }
}

trait Context<T> {
    fn context(self, what: &str) -> Result<T, String>;
    fn with_context<F: FnOnce() -> String>(self, what: F) -> Result<T, String>;
}

impl<T, E: Explain> Context<T> for Result<T, E> {
    fn context(self, what: &str) -> Result<T, String> {
        match self {
            Ok(v) => Ok(v),
            Err(e) => Err(e.explain(what)),
        }
    }
    fn with_context<F: FnOnce() -> String>(self, what: F) -> Result<T, String> {
        match self {
            Ok(v) => Ok(v),
            Err(e) => Err(e.explain(&what())),
        }
    }
}

fn number(text: &str) -> Result<u32, NotANumber> {
    text.parse().map_err(|_| NotANumber(text.to_string()))
}

fn size(text: &str) -> Result<u32, String> {
    let n = number(text).with_context(|| format!("size {}", text.len()))?;
    let twice = n.checked_mul(2).ok_or(NotANumber("twice".into()));
    twice.context("doubling")
}

/// Like `grep_printer::JSONSink`: holds what is a handle for some `W`.
struct Shift<'w, W> {
    worker: &'w mut Worker<W>,
    seen: usize,
}

impl<'w, W: Sink> Shift<'w, W> {
    fn new(worker: &'w mut Worker<W>) -> Shift<'w, W> {
        Shift { worker, seen: 0 }
    }

    fn look(&mut self, what: &str) -> std::io::Result<()> {
        self.seen += self.worker.search(what)?;
        Ok(())
    }
}

fn shift(worker: &mut Worker<Memory>) -> std::io::Result<usize> {
    let mut shift = Shift::new(worker);
    shift.look("hay")?;
    shift.look("needle")?;
    Ok(shift.seen)
}

fn parse(text: &str) -> Outcome<Worker<Memory>> {
    parse_low(text).and_then(|low| {
        if low > 100 {
            return Outcome::Err(format!("{low} is too many"));
        }
        let text = "a line\n".repeat(low as usize);
        Outcome::Ok(Worker::new(&text, memory()))
    })
}

fn parse_low(text: &str) -> Outcome<u32> {
    if text == "help" {
        return Outcome::Special(1);
    }
    match size(text) {
        Ok(n) => Outcome::Ok(n),
        Err(e) => Outcome::Err(e),
    }
}

fn memory() -> Memory {
    Memory {
        inner: Cursor::new(vec![]),
    }
}

fn run<W: Sink>(text: &str, sink: W) -> std::io::Result<()> {
    let mut worker = Worker::new(text, sink);
    let seen = worker.search("needle")?;
    println!("{seen} lines, {}", worker.report());
    Ok(())
}

struct Stack<T>(Vec<T>);

impl<T> Stack<T> {
    /// An inline const of a generic function, which Charon leaves unevaluated.
    fn width(&self) -> usize {
        self.0.len() + const { 3 }
    }
}

fn main() {
    println!("{}", Stack(vec![1, 2]).width());
    intervals::check();
    projections::check();
    ids::check();
    pieces::check();
    pieces::check_searches();
    ranges::check();
    visitors::run();
    let layout = Layout { width: 2, indent: "> " };
    println!("{} {} {}", line("abcdef", 3), line("abcdef", &layout), line("abcdef", layout));
    let text = "hay\na needle\nhay\nneedles\n";
    run(text, memory()).unwrap();
    let counter = Counter {
        bytes: 0,
        scratch: Cursor::new(vec![]),
    };
    run(text, counter).unwrap();
    let mut worker = Worker::new(text, memory());
    println!("{:?}", worker.tally(&["a", "hay", "needle"]).unwrap());
    println!("{}", shift(&mut Worker::new(text, memory())).unwrap());
    for arg in ["3", "help", "x", "99", "4294967295"] {
        match parse(arg) {
            Outcome::Special(mode) => println!("{arg}: special {mode}"),
            Outcome::Ok(mut worker) => {
                let seen = worker.search("line").unwrap();
                println!("{arg}: {seen} lines, {}", worker.report());
            }
            Outcome::Err(err) => println!("{arg}: {err}"),
        }
    }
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

fn line<'a, O: Into<Layout<'a>>>(text: &str, options: O) -> String {
    let options: Layout = options.into();
    format!("{}{}", options.indent, &text[..options.width.min(text.len())])
}
