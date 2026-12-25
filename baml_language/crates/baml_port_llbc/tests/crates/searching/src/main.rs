//! The top-level loop of a search tool: handles that are generic over a
//! writer, an iterator that lives in Rust, and arguments read by field.

use std::io::{self, BufRead, Cursor, Write};
use std::process::ExitCode;
use std::sync::Mutex;

#[derive(Debug)]
enum Error {
    Args(String),
    Io(io::Error),
}

impl From<io::Error> for Error {
    fn from(err: io::Error) -> Error {
        Error::Io(err)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Args(message) => write!(f, "{message}"),
            Error::Io(err) => write!(f, "io: {err}"),
        }
    }
}

type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Debug)]
struct Haystack {
    name: String,
    text: String,
}

impl Haystack {
    fn name(&self) -> &str {
        &self.name
    }
}

/// Gives what it finds one at a time, and keeps state BAML can't hold.
struct Walk {
    entries: Cursor<Vec<u8>>,
}

impl Iterator for Walk {
    type Item = io::Result<String>;

    fn next(&mut self) -> Option<io::Result<String>> {
        let mut line = String::new();
        match self.entries.read_line(&mut line) {
            Err(err) => Some(Err(err)),
            Ok(0) => None,
            Ok(_) => Some(Ok(line.trim_end().to_string())),
        }
    }
}

#[derive(Clone, Debug)]
struct HaystackBuilder {
    skip_hidden: bool,
}

impl HaystackBuilder {
    fn build_from_result(&self, result: io::Result<String>) -> Option<Haystack> {
        match result {
            Ok(line) => {
                let (name, text) = line.split_once(':')?;
                if self.skip_hidden && name.starts_with('.') {
                    return None;
                }
                Some(Haystack {
                    name: name.to_string(),
                    text: text.to_string(),
                })
            }
            Err(err) => {
                eprintln!("{err}");
                None
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Stats {
    searches: u64,
    matches: u64,
}

impl std::ops::AddAssign for Stats {
    fn add_assign(&mut self, other: Stats) {
        self.searches += other.searches;
        self.matches += other.matches;
    }
}

struct Output {
    inner: io::LineWriter<io::Stdout>,
}

impl Write for Output {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

struct Printer<W> {
    wtr: W,
    seen: Mutex<u64>,
}

impl<W: Write> Printer<W> {
    fn get_mut(&mut self) -> &mut W {
        &mut self.wtr
    }
}

#[derive(Clone, Debug, Default)]
struct SearchResult {
    has_match: bool,
    stats: Option<Stats>,
}

impl SearchResult {
    fn has_match(&self) -> bool {
        self.has_match
    }
    fn stats(&self) -> Option<&Stats> {
        self.stats.as_ref()
    }
}

struct SearchWorker<W> {
    pattern: String,
    printer: Printer<W>,
}

impl<W: Write> SearchWorker<W> {
    fn search(&mut self, haystack: &Haystack) -> io::Result<SearchResult> {
        if haystack.name == "broken" {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"));
        }
        if haystack.name == "locked" {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "locked"));
        }
        let has_match = haystack.text.contains(&self.pattern);
        if has_match {
            *self.printer.seen.lock().unwrap() += 1;
            writeln!(self.printer.wtr, "{}: {}", haystack.name, haystack.text)?;
        }
        let stats = Stats {
            searches: 1,
            matches: u64::from(has_match),
        };
        Ok(SearchResult {
            has_match,
            stats: Some(stats),
        })
    }

    fn printer(&mut self) -> &mut Printer<W> {
        &mut self.printer
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SearchMode {
    Standard,
    Count,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Search(SearchMode),
    Files,
    Types,
}

/// Holds a lock, so it is a handle in BAML.
struct Args {
    mode: Mode,
    input: String,
    pattern: String,
    reverse: bool,
    stats: bool,
    types: Mutex<Vec<(String, String)>>,
    threads: usize,
}

impl Args {
    fn parse(mode: &str, pattern: &str, input: &str) -> Result<Args> {
        let mode = match mode {
            "search" => Mode::Search(SearchMode::Standard),
            "count" => Mode::Search(SearchMode::Count),
            "files" => Mode::Files,
            "types" => Mode::Types,
            _ => return Err(Error::Args(format!("unknown mode: {mode}"))),
        };
        Ok(Args {
            mode,
            input: input.to_string(),
            pattern: pattern.to_string(),
            reverse: pattern.len() > 2,
            stats: mode == Mode::Search(SearchMode::Count),
            types: Mutex::new(vec![("rust".to_string(), "*.rs".to_string())]),
            threads: 1,
        })
    }
    fn mode(&self) -> Mode {
        self.mode
    }
    fn threads(&self) -> usize {
        self.threads
    }
    fn haystack_builder(&self) -> HaystackBuilder {
        HaystackBuilder { skip_hidden: true }
    }
    fn walk(&self) -> Result<Walk> {
        if self.input.is_empty() {
            return Err(Error::Args("nothing to search".to_string()));
        }
        Ok(Walk {
            entries: Cursor::new(self.input.clone().into_bytes()),
        })
    }
    fn stats(&self) -> Option<Stats> {
        self.stats.then(Stats::default)
    }
    fn sort<'a, I>(&self, haystacks: I) -> Box<dyn Iterator<Item = Haystack> + 'a>
    where
        I: Iterator<Item = Haystack> + 'a,
    {
        if !self.reverse {
            return Box::new(haystacks);
        }
        let mut all = haystacks.collect::<Vec<_>>();
        all.sort_by(|a, b| a.name().cmp(b.name()).reverse());
        Box::new(all.into_iter())
    }
    fn printer<W: Write>(&self, wtr: W) -> Printer<W> {
        Printer {
            wtr,
            seen: Mutex::new(0),
        }
    }
    fn worker<W: Write>(&self, printer: Printer<W>) -> Result<SearchWorker<W>> {
        if self.pattern.is_empty() {
            return Err(Error::Args("empty pattern".to_string()));
        }
        Ok(SearchWorker {
            pattern: self.pattern.clone(),
            printer,
        })
    }
    fn stdout(&self) -> Output {
        Output {
            inner: io::LineWriter::new(io::stdout()),
        }
    }
    fn types(&self) -> std::sync::MutexGuard<'_, Vec<(String, String)>> {
        self.types.lock().unwrap()
    }
}

fn print_stats<W: Write>(mode: SearchMode, stats: &Stats, mut wtr: W) -> io::Result<()> {
    if mode == SearchMode::Count {
        writeln!(wtr, "{} of {}", stats.matches, stats.searches)?;
    }
    Ok(())
}

fn search(args: &Args, mode: SearchMode) -> Result<bool> {
    let haystack_builder = args.haystack_builder();
    let unsorted = args
        .walk()?
        .filter_map(|result| haystack_builder.build_from_result(result));
    let haystacks = args.sort(unsorted);

    let mut matched = false;
    let mut searched = false;
    let mut stats = args.stats();
    let mut searcher = args.worker(args.printer(args.stdout()))?;
    for haystack in haystacks {
        searched = true;
        let search_result = match searcher.search(&haystack) {
            Ok(search_result) => search_result,
            Err(err) if err.kind() == io::ErrorKind::BrokenPipe => break,
            Err(err) => {
                println!("{}: {}", haystack.name(), err);
                continue;
            }
        };
        matched = matched || search_result.has_match();
        if let Some(ref mut stats) = stats {
            *stats += *search_result.stats().unwrap();
        }
    }
    if !searched {
        println!("nothing searched");
    }
    if let Some(ref stats) = stats {
        let wtr = searcher.printer().get_mut();
        let _ = print_stats(mode, stats, wtr);
    }
    Ok(matched)
}

fn files(args: &Args) -> Result<bool> {
    let haystack_builder = args.haystack_builder();
    let unsorted = args
        .walk()?
        .filter_map(|result| haystack_builder.build_from_result(result));
    let haystacks = args.sort(unsorted);
    let mut matched = false;
    let mut out = args.stdout();
    for haystack in haystacks {
        matched = true;
        if let Err(err) = writeln!(out, "{}", haystack.name()) {
            if err.kind() == io::ErrorKind::BrokenPipe {
                break;
            }
            return Err(err.into());
        }
    }
    Ok(matched)
}

fn types(args: &Args) -> Result<ExitCode> {
    let mut count = 0;
    let mut stdout = args.stdout();
    for (name, glob) in args.types().iter() {
        count += 1;
        stdout.write_all(name.as_bytes())?;
        stdout.write_all(b": ")?;
        stdout.write_all(glob.as_bytes())?;
        stdout.write_all(b"\n")?;
    }
    Ok(ExitCode::from(if count == 0 { 1 } else { 0 }))
}

fn run(args: Result<Args>) -> Result<ExitCode> {
    let args = args?;
    let matched = match args.mode() {
        Mode::Search(mode) if args.threads() == 1 => search(&args, mode)?,
        Mode::Search(_) => false,
        Mode::Files => files(&args)?,
        Mode::Types => return types(&args),
    };
    Ok(if matched {
        ExitCode::from(0)
    } else {
        ExitCode::from(1)
    })
}

const TREE: &str = "b:foo bar\na:bar\n.hidden:foo\nlocked:foo\nc:foofoo\nbroken:x\nz:foo\n";

fn main() -> ExitCode {
    let runs = [
        ("search", "fo", TREE),
        ("count", "foo", TREE),
        ("count", "foo", ".a:foo\n"),
        ("files", "x", TREE),
        ("types", "x", ""),
        ("search", "", TREE),
        ("search", "x", ""),
        ("serach", "x", ""),
    ];
    for (mode, pattern, input) in runs {
        match run(Args::parse(mode, pattern, input)) {
            Ok(code) => println!("{mode} {}", code == ExitCode::from(0)),
            Err(err) => println!("{mode} failed: {err}"),
        }
    }
    ExitCode::from(0)
}
