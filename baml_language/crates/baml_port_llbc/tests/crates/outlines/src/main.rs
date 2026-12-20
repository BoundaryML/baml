//! Functions that call Rust the port can't reach from BAML. Each still runs
//! as BAML, with the statements that make those calls left in Rust.

use std::io::{BufRead, Cursor, Seek, SeekFrom};

/// Holds a reader, so it crosses to BAML as a handle.
struct Reader {
    inner: Cursor<Vec<u8>>,
    lines: usize,
}

impl Reader {
    fn new(text: &str) -> Reader {
        Reader {
            inner: Cursor::new(text.as_bytes().to_vec()),
            lines: 0,
        }
    }

    const FAILED: usize = 0;

    /// Two statements in Rust, each setting a local the rest reads.
    fn scan(&mut self, limit: usize) -> usize {
        let mut longest = 0;
        let mut seen = 0;
        while seen < limit {
            let mut line = String::new();
            let read = self.inner.read_line(&mut line).unwrap_or(Self::FAILED);
            if read == 0 {
                break;
            }
            if read > longest {
                longest = read;
            }
            seen += 1;
        }
        let at = self.inner.position();
        longest * 100 + seen * 10 + at as usize
    }

    /// The statement sets a local or returns an error.
    fn skip(&mut self, by: i64) -> std::io::Result<u64> {
        let at = self.inner.seek(SeekFrom::Current(by))?;
        Ok(at + self.lines as u64)
    }

    /// The function's value is an expression in Rust.
    fn position_after(&mut self, lines: usize) -> u64 {
        let seen = self.scan(lines) as u64;
        if seen == 0 {
            return 7;
        }
        seen + self.inner.position()
    }

    /// Its value may be an error.
    fn rewind(&mut self, by: i64) -> std::io::Result<()> {
        if by == 0 {
            return Ok(());
        }
        let back = -by;
        self.inner.seek_relative(back)
    }

    /// One arm stays in Rust, and sets a local from before it.
    fn place(&mut self, by: Option<u64>) -> u64 {
        let mut at = 1;
        match by {
            None => at += self.inner.position(),
            Some(by) => at += by,
        }
        at * 2
    }
}

/// The statements set a local or return nothing.
fn add_line(reader: &mut Reader, words: &mut Vec<String>) {
    let mut line = String::new();
    if reader.inner.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    words.push(line.trim_end().to_string());
    words.push("end".to_string());
}

/// The statements declare a local of their own and change a parameter.
fn count_line(reader: &mut Reader) -> usize {
    let before = reader.lines;
    let mut line = String::new();
    if reader.inner.read_line(&mut line).unwrap_or(0) > 0 {
        reader.lines += 1;
    }
    before + 1
}

/// The statements return from the function.
fn first_byte(text: &str) -> u64 {
    let reader = Reader::new(text);
    if reader.inner.get_ref().is_empty() {
        return 0;
    }
    let total = text.len() as u64;
    total * 2
}

/// The statements return an error of the function's.
fn seek_before_start(text: &str, by: i64) -> std::io::Result<i64> {
    let mut reader = Reader::new(text);
    reader.inner.seek(SeekFrom::Current(by))?;
    Ok(by + 1)
}

fn line_length(reader: &mut Reader) -> u64 {
    reader.scan(1) as u64
}

/// The statement lends a local that the function declared `mut`.
fn length_after(text: &str, by: i64) -> u64 {
    let mut reader = Reader::new(text);
    let sum = reader.inner.seek(SeekFrom::Current(by)).unwrap_or(0) + line_length(&mut reader);
    sum * 2
}

/// The statement needs the `use` of the block it is in.
fn bytes_after(text: &str, by: u64) -> usize {
    let mut left = 0;
    if by > 0 {
        use std::io::Read as _;
        let mut inner = Cursor::new(text.as_bytes().to_vec());
        inner.set_position(by);
        left += inner.bytes().count();
    }
    left * 3
}

/// The statement borrows a local it only reads, next to others' text.
fn longest_name(reader: &mut Reader, text: &str, names: &[String]) -> String {
    let own = text.to_uppercase();
    let mut longest = 0;
    if reader.inner.position() == 0 {
        let all = std::iter::once(&own)
            .chain(names)
            .map(|own| String::len(&own));
        longest += all.max().unwrap_or(0);
    }
    format!("{own} {longest}")
}

/// Data without a `Clone`.
enum Order {
    Name,
    Size { reverse: bool },
}

#[derive(Clone)]
struct Catalog {
    names: Vec<String>,
    source: Cursor<Vec<u8>>,
}

impl Catalog {
    fn position(&self) -> u64 {
        self.source.position()
    }
}

/// Holds a handle, so it is one itself.
struct Settings {
    order: Option<Order>,
    catalog: Catalog,
    reader: Reader,
}

impl Settings {
    fn new(order: Option<Order>) -> Settings {
        let mut reader = Reader::new("a\nb\n");
        reader.inner.seek(SeekFrom::Start(1)).unwrap();
        let catalog = Catalog {
            names: vec!["x".to_string(), "y".to_string()],
            source: Cursor::new(vec![1, 2, 3]),
        };
        Settings {
            order,
            catalog,
            reader,
        }
    }

    /// Its result borrows a handle.
    fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    /// Its result borrows a list from a handle inside this one.
    fn names(&self) -> &[String] {
        &self.catalog.names
    }

    /// It reads data that has no `Clone` from a handle.
    fn order(&self) -> &'static str {
        match self.order {
            None => "none",
            Some(Order::Name) => "name",
            Some(Order::Size { reverse: true }) => "largest",
            Some(Order::Size { reverse: false }) => "smallest",
        }
    }
}

struct Failure {
    text: String,
}

fn failure(err: std::io::Error, mut cause: Cursor<&str>) -> Failure {
    let mut line = String::new();
    let _ = cause.read_line(&mut line);
    Failure {
        text: format!("{line}: {err}"),
    }
}

/// The statement moves a local and returns.
fn seek_all(text: &str, all: &[i64]) -> Result<i64, Failure> {
    let mut sum = 0;
    for by in all {
        if let Err(err) = seek_before_start(text, *by) {
            if err.kind() != std::io::ErrorKind::InvalidInput {
                continue;
            }
            return Err(failure(err, Cursor::new("seeking")));
        }
        sum += by;
    }
    Ok(sum)
}

trait Sink {
    fn put(&mut self, text: &str);
}

struct Lines(Vec<String>);

impl Sink for Lines {
    fn put(&mut self, text: &str) {
        self.0.push(text.to_string());
    }
}

struct Count(usize);

impl Sink for Count {
    fn put(&mut self, text: &str) {
        self.0 += text.len();
    }
}

/// Holds whatever it is given. Its statements in Rust don't name that type.
struct Printer<S> {
    sink: S,
    from: u64,
}

impl<S: Sink> Printer<S> {
    fn print(&mut self, text: &str) -> usize {
        let mut line = String::new();
        let mut cursor = Cursor::new(text);
        cursor.seek(SeekFrom::Start(self.from)).unwrap_or(0);
        let read = cursor.read_line(&mut line).unwrap_or(0);
        self.sink.put(line.trim_end());
        read
    }
}

fn with_end<S>(sink: S, mut of: Cursor<&str>) -> (S, u64) {
    let end = of.seek(SeekFrom::End(0)).unwrap_or(0);
    (sink, end)
}

/// The statement in Rust takes `sink`, but calls nothing on it.
fn printer_for<S: Sink>(sink: S, from: &str) -> Printer<S> {
    let (sink, from) = with_end(sink, Cursor::new(from));
    Printer { sink, from }
}

fn print_to<S: Sink>(sink: S, texts: &[&str]) -> (S, usize) {
    let mut printer = printer_for(sink, "-");
    let read = texts.iter().map(|text| printer.print(text)).sum();
    (printer.sink, read)
}

/// The statements that stay in Rust name a type declared in the function,
/// which a function of the module can't: all of it stays in Rust.
fn place_after(text: &str, by: u64) -> u64 {
    struct Placed(Cursor<Vec<u8>>);
    let length = text.len() as u64;
    let mut placed = Placed(Cursor::new(text.as_bytes().to_vec()));
    placed.0.seek(SeekFrom::Start(by)).unwrap();
    length * 10 + placed.0.position()
}

/// The statement that stays in Rust calls a function declared in the
/// function, which names a constant declared there: its outline has both.
fn sought(text: &str, by: u64) -> u64 {
    const BASE: u64 = 10;
    fn at(cursor: &mut Cursor<Vec<u8>>, by: u64) -> u64 {
        cursor.seek(SeekFrom::Start(by)).unwrap() * BASE
    }
    let length = text.len() as u64;
    let mut cursor = Cursor::new(text.as_bytes().to_vec());
    let place = at(&mut cursor, by);
    length + place
}

/// The statement writes to an array of the function, which has what it
/// wrote after it.
fn first_bytes(text: &str) -> u64 {
    use std::io::Read as _;
    let mut head = [0u8; 4];
    let mut reader = Reader::new(text);
    let read = reader.inner.read(&mut head).unwrap_or(0) as u64;
    let sum: u64 = head.iter().map(|byte| u64::from(*byte)).sum();
    read * 1000 + sum
}

struct Tally {
    seen: u64,
}

/// The statement writes through a `&mut` to a value that BAML has a copy
/// of, so it is not taken out alone: the caller sees what it wrote.
fn tally_after(tally: &mut Tally, text: &str, by: u64) -> u64 {
    let mut reader = Reader::new(text);
    tally.seen += reader.inner.seek(SeekFrom::Start(by)).unwrap_or(0);
    tally.seen * 2
}

/// A local the statements declare ends with an outline of them, so what
/// they leave to the rest may not borrow from it: the statement that takes
/// what it needs of the borrow goes with them.
fn rest_after(text: &str, by: u64) -> String {
    let mut cursor = Cursor::new(text.as_bytes().to_vec());
    let at = cursor.seek(SeekFrom::Start(by)).unwrap_or(0) as usize;
    let rest = &cursor.get_ref()[at..];
    let size = rest.len();
    format!("{size} after {by}")
}

/// What they leave may borrow from what they were lent.
fn word_after<'t>(text: &'t str, by: u64) -> &'t str {
    let at = Cursor::new(text).seek(SeekFrom::Start(by)).unwrap_or(0) as usize;
    let word = text[at..].split(' ').next().unwrap_or("");
    word.trim_end_matches('.')
}

/// A macro compares a local the outline borrows with one of its own.
fn checked_line(reader: &mut Reader, want: String) -> usize {
    assert_eq!(want, {
        let mut line = String::new();
        reader.inner.read_line(&mut line).unwrap_or(0);
        line
    });
    want.len()
}

fn main() {
    println!("{}", checked_line(&mut Reader::new("first\nnext"), "first\n".to_string()));
    println!("{} {}", rest_after("three", 2), word_after("one two. three", 4));
    println!("{} {}", first_bytes("ab"), first_bytes("abcdef"));
    let mut tally = Tally { seen: 1 };
    println!("{} {}", tally_after(&mut tally, "four", 3), tally.seen);
    println!("{}", place_after("three", 2));
    println!("{}", sought("three", 2));
    println!("{}", bytes_after("one", 1));
    let names = ["four".to_string(), "seven".to_string()];
    println!("{}", longest_name(&mut Reader::new("a"), "six", &names));
    println!("{}", length_after("one\nthree\n", 4));
    let (lines, read) = print_to(Lines(vec![]), &["abc\nd", "xyz"]);
    println!("printed {} {read}", lines.0.join("|"));
    println!("printed {}", print_to(Count(0), &["abc\nd", "xyz"]).0.0);
    search();
    let mut reader = Reader::new("one\ntwo\n");
    let before = count_line(&mut reader) + count_line(&mut reader) + count_line(&mut reader);
    println!("lines {before}");
    println!("bytes {} {}", first_byte(""), first_byte("abc"));
    for by in [1, -1] {
        match seek_before_start("abc", by) {
            Ok(at) => println!("at {at}"),
            Err(err) => println!("{:?}", err.kind()),
        }
    }
    for order in [
        None,
        Some(Order::Name),
        Some(Order::Size { reverse: true }),
        Some(Order::Size { reverse: false }),
    ] {
        println!("order {}", Settings::new(order).order());
    }
    let mut reader = Reader::new("a\nlonger\nb\n");
    println!("place {} {}", reader.place(None), reader.place(Some(4)));
    println!("scan {}", reader.scan(2));
    println!("place {}", reader.place(None));
    for by in [0, 3, 30] {
        match reader.rewind(by) {
            Ok(()) => println!("rewound {}", reader.place(None)),
            Err(err) => println!("{:?}", err.kind()),
        }
    }
    println!(
        "after {} {}",
        reader.position_after(1),
        reader.position_after(9)
    );
    let mut words = vec![];
    add_line(&mut reader, &mut words);
    add_line(&mut reader, &mut words);
    println!("words {}", words.join(","));
    for by in [-2, -20] {
        match reader.skip(by) {
            Ok(at) => println!("skipped to {at}"),
            Err(err) => println!("{:?}", err.kind()),
        }
    }
    let settings = Settings::new(None);
    println!("at {}", settings.catalog().position());
    println!("names {}", settings.names().join(" "));
    println!("line {}", settings.reader.lines);
    for all in [vec![1, 2], vec![1, -1]] {
        match seek_all("abc", &all) {
            Ok(sum) => println!("sum {sum}"),
            Err(failure) => println!("{}", failure.text),
        }
    }
}

struct Patterns {
    all: Vec<String>,
    literal: bool,
}

/// No part of it needs Rust, so it stays a class of BAML's own though some of
/// its methods have statements that do.
struct Search {
    patterns: Patterns,
    start: u64,
    depth: Option<usize>,
    /// Shared state can't cross by value, so a whole `Search` couldn't either.
    runs: std::cell::Cell<usize>,
}

impl Search {
    /// The statement reads only fields.
    fn first_at(&self, text: &str) -> u64 {
        let mut cursor = Cursor::new(text);
        let at =
            cursor.seek(SeekFrom::Start(self.start)).unwrap_or(0) + self.patterns.all.len() as u64;
        self.runs.set(self.runs.get() + 1);
        if self.patterns.literal { at } else { at + 100 }
    }

    /// A closure reads them, and a macro.
    fn report(&self) -> String {
        let mut line = String::new();
        let read = Cursor::new(format!("{}:{}", self.start, self.patterns.all.join("+")))
            .read_line(&mut line)
            .map(|n| n + self.depth.unwrap_or(self.patterns.all.len()))
            .unwrap_or(0);
        format!("{line} {read}")
    }
}

fn search() {
    let mut search = Search {
        patterns: Patterns {
            all: vec!["a".to_string(), "bc".to_string()],
            literal: true,
        },
        start: 3,
        depth: None,
        runs: std::cell::Cell::new(0),
    };
    println!("first {} {}", search.first_at("abcdef"), search.report());
    search.patterns.literal = false;
    search.depth = Some(20);
    println!("first {} {}", search.first_at("abcdef"), search.report());
    println!("runs {}", search.runs.get());
}
