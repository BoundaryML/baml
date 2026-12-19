//! Calls between ported code and types BAML holds as handles.

use std::fmt::Arguments;
use std::io::{BufRead, BufWriter, Cursor, Stdout, Write};

/// Holds a reader, so it crosses to BAML as a handle.
struct Lines {
    inner: Cursor<Vec<u8>>,
    prefix: String,
}

impl Lines {
    fn new(text: &str) -> Lines {
        Lines {
            inner: Cursor::new(text.as_bytes().to_vec()),
            prefix: String::new(),
        }
    }

    /// Returns the handle it is given.
    fn prefix(&mut self, prefix: &str) -> &mut Lines {
        self.prefix = prefix.to_string();
        let _ = self.inner.fill_buf();
        self
    }

    /// Returns the handle it is given, or an error.
    fn skip(&mut self, lines: usize) -> Result<&mut Lines, String> {
        for _ in 0..lines {
            let mut line = String::new();
            if self.inner.read_line(&mut line).unwrap_or(0) == 0 {
                return Err(format!("fewer than {lines} lines"));
            }
        }
        Ok(self)
    }

    /// Takes text that is formatted only when the call is made.
    fn next(&mut self, label: Arguments) -> String {
        let mut line = String::new();
        let _ = self.inner.read_line(&mut line);
        format!("{}{label}={}", self.prefix, line.trim_end())
    }
}

fn build(text: &str, skip: usize) -> Result<Lines, String> {
    let mut lines = Lines::new(text);
    lines.prefix("draft").prefix("> ");
    lines.skip(skip)?.prefix("# ");
    Ok(lines)
}

enum Mark {
    Plain,
    Text(String),
}

impl Mark {
    fn text(self) -> String {
        match self {
            Mark::Plain => String::new(),
            Mark::Text(text) => text,
        }
    }
}

/// Implemented by types that only a trait object names.
trait Rule: Sync {
    fn name(&self) -> &'static str;
    fn short(&self) -> Option<char> {
        None
    }
    fn apply(&self, text: &str) -> Result<String, String>;
    /// Sets a field of a handle, so implementations stay in Rust.
    fn mark(&self, lines: &mut Lines, with: Mark) -> Result<(), String>;
    /// Sets a field of the handle it is given, and returns that handle.
    fn tag<'a>(&self, lines: &'a mut Lines) -> &'a mut Lines;
}

struct Upper;

impl Rule for Upper {
    fn name(&self) -> &'static str {
        "upper"
    }
    fn short(&self) -> Option<char> {
        Some('u')
    }
    fn apply(&self, text: &str) -> Result<String, String> {
        Ok(text.to_uppercase())
    }
    fn mark(&self, lines: &mut Lines, _: Mark) -> Result<(), String> {
        std::str::from_utf8(lines.inner.get_ref().split_at(1).0)
            .map_err(|e| e.to_string())
            .and_then(|s| Err(format!("{s}{}", Mark::Plain.text())))
    }
    /// All of it stays in Rust, for its pointer, behind a binding that
    /// returns nothing: the method BAML has of it gives back `lines`.
    fn tag<'a>(&self, lines: &'a mut Lines) -> &'a mut Lines {
        let prefix: *mut String = &mut lines.prefix;
        // SAFETY: the pointer is of a reference.
        unsafe { *prefix = "upper ".to_string() };
        lines
    }
}

struct Pick {
    line: usize,
}

impl Rule for Pick {
    fn name(&self) -> &'static str {
        "pick"
    }
    fn apply(&self, text: &str) -> Result<String, String> {
        let mut lines = build(text, self.line)?;
        Ok(lines.next(format_args!("{}", self.line)))
    }
    fn mark(&self, lines: &mut Lines, with: Mark) -> Result<(), String> {
        lines.prefix = with.text().repeat(self.line);
        Ok(())
    }
    fn tag<'a>(&self, lines: &'a mut Lines) -> &'a mut Lines {
        lines.prefix = format!("pick {} ", self.line);
        lines
    }
}

static RULES: &[&dyn Rule] = &[&Upper, &Pick { line: 1 }, &Pick { line: 9 }];

fn describe(rule: &dyn Rule) -> String {
    match rule.short() {
        Some(c) => format!("-{c}, --{}", rule.name()),
        None => format!("--{}", rule.name()),
    }
}

fn report(rule: &dyn Rule, text: &str) {
    match rule.apply(text) {
        Ok(out) => println!("{}: {out}", describe(rule)),
        Err(err) => println!("{} failed: {err}", describe(rule)),
    }
    let mut lines = Lines::new(text);
    match rule.mark(&mut lines, Mark::Text("*".to_string())) {
        Ok(()) => println!("{}", lines.next(format_args!("marked"))),
        Err(err) => println!("{err}"),
    }
    let mut lines = Lines::new(text);
    println!("{}", rule.tag(&mut lines).next(format_args!("tagged")));
}

/// Changed by code that could be BAML and read by code that can't, so all of
/// it stays in Rust.
static SEEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(3);

fn set_seen(n: usize) {
    SEEN.store(n, std::sync::atomic::Ordering::SeqCst);
}

fn seen() -> usize {
    SEEN.load(std::sync::atomic::Ordering::SeqCst)
}

fn seen_by_rust() -> usize {
    let n = seen();
    let p: *const usize = &n;
    unsafe { *p }
}

fn show_seen() {
    println!("{} {}", seen(), seen_by_rust());
    set_seen(8);
    println!("{} {}", seen(), seen_by_rust());
}

/// Writes what it buffers when it is dropped.
struct Output {
    inner: BufWriter<Stdout>,
}

impl Output {
    fn new() -> Output {
        Output {
            inner: BufWriter::new(std::io::stdout()),
        }
    }

    fn put(&mut self, text: &str) {
        let _ = self.inner.write_all(text.as_bytes());
    }
}

/// A handle that copies without a call, so its `clone` is only a copy.
#[derive(Clone, Copy)]
struct Kind {
    id: std::any::TypeId,
}

impl Kind {
    fn text() -> Kind {
        Kind {
            id: std::any::TypeId::of::<String>(),
        }
    }

    fn byte() -> Kind {
        Kind {
            id: std::any::TypeId::of::<u8>(),
        }
    }

    fn is(self, other: Kind) -> bool {
        self.id == other.id
    }
}

struct Kinds {
    own: Kind,
}

impl Kinds {
    fn own(&self) -> Kind {
        self.own
    }
}

fn show_kinds() {
    let kinds = Kinds { own: Kind::text() };
    let own = kinds.own();
    println!("{} {}", own.is(Kind::text()), kinds.own().is(Kind::byte()));
    println!("{}", own.clone().is(kinds.own()));
}

trait Factory {
    type Parser: std::fmt::Debug;
    fn parser() -> Self::Parser;
}

impl Factory for bool {
    type Parser = &'static str;
    fn parser() -> &'static str {
        "bool"
    }
}

impl Factory for String {
    type Parser = u32;
    fn parser() -> u32 {
        7
    }
}

/// Like clap's `_infer_ValueParser_for`: only its type argument matters.
struct Infer<T>(std::marker::PhantomData<T>);

impl<T> Infer<T> {
    /// Stays in Rust, and so each use of the type is a handle.
    fn new() -> Self {
        let _: [u8; 4] = unsafe { std::mem::transmute(1u32) };
        Infer(std::marker::PhantomData)
    }
}

/// Generic over a type whose uses are handles.
fn chosen<P: Factory>(_of: &Infer<P>) -> P::Parser {
    P::parser()
}

fn show_inferred() {
    println!("{:?}", chosen(&Infer::<bool>::new()));
    println!("{:?}", chosen(&Infer::<String>::new()));
}

/// Generic, with a derived `clone`: a copy BAML makes is one of a use that
/// is no handle, and not of one that is.
#[derive(Clone)]
enum Found<T> {
    Nowhere,
    At(T),
}

impl<T> Found<T> {
    /// Stays in Rust, and so each use of the type is a handle.
    fn at(at: T) -> Self {
        let _: [u8; 4] = unsafe { std::mem::transmute(1u32) };
        Found::At(at)
    }
}

/// Holds a handle, which its derived `clone` clones.
#[derive(Clone)]
struct Kept {
    found: Found<()>,
    times: usize,
}

impl Kept {
    fn is_found(&self) -> bool {
        match self.found {
            Found::Nowhere => false,
            Found::At(()) => true,
        }
    }
}

/// A static that holds a handle. Rust makes its value, which a BAML global
/// can't call for, so it is made where it is read.
static NOWHERE: Kept = Kept {
    found: Found::Nowhere,
    times: 4,
};

fn show_nowhere() {
    println!("{} {}", NOWHERE.is_found(), NOWHERE.times);
}

fn show_kept() {
    let kept = Kept {
        found: Found::at(()),
        times: 2,
    };
    let again = kept.clone();
    println!("{} {}", again.is_found(), again.times + kept.times);
    let nowhere = Kept {
        found: Found::Nowhere,
        times: 0,
    };
    println!("{}", nowhere.clone().is_found());
}

/// A handle whose drop shows.
struct Noisy {
    name: String,
}

impl Noisy {
    /// Stays in Rust, and so the type is a handle.
    fn new(name: &str) -> Noisy {
        let _: [u8; 4] = unsafe { std::mem::transmute(1u32) };
        Noisy {
            name: name.to_string(),
        }
    }
}

impl Drop for Noisy {
    fn drop(&mut self) {
        println!("dropped {}", self.name);
    }
}

/// A loop over handles that only ends when it has taken each, as the way out
/// of it through a call that never returns is one out of the program: each
/// is dropped where the loop is through with it, and none after the loop.
fn show_each(listed: usize, most: usize) -> usize {
    let mut all = vec![];
    for n in 0..listed {
        all.push(Noisy::new(&format!("each {n}")));
    }
    if most == 0 {
        return 0;
    }
    let count = all.len();
    if !all.is_empty() {
        for one in all {
            let line = format!("held {}", one.name.len().min(most));
            if let Err(err) = writeln!(std::io::stdout().lock(), "{line}") {
                if err.kind() == std::io::ErrorKind::BrokenPipe {
                    std::process::exit(0);
                } else {
                    std::process::exit(2);
                }
            }
        }
    }
    println!("after each");
    count
}

/// Each handle is dropped where its owner's scope ends, and neither when
/// nothing more reads it nor only when the program ends.
fn show_dropped(listed: usize) {
    let _outer = Noisy::new("outer");
    {
        let _inner = Noisy::new("inner");
        println!("in the block");
    }
    let moved = Noisy::new("moved");
    let mut kept = vec![moved];
    for n in 0..listed {
        kept.push(Noisy::new(&format!("listed {n}")));
    }
    let first = kept.remove(0);
    println!("before the list");
    drop(kept);
    println!("after the list, with {}", first.name.len());
}

fn main() {
    show_dropped(2);
    println!("{} {}", show_each(3, 5), show_each(1, 0));
    show_kinds();
    show_kept();
    show_nowhere();
    show_inferred();
    show_seen();
    for rule in RULES {
        report(*rule, "one\ntwo\nthree");
    }
    let found = RULES.iter().find(|r| r.name() == "pick");
    println!("{}", found.map_or("none", |r| r.name()));
    let at = RULES.iter().position(|r| r.short().is_none());
    println!("{at:?}");
    let mut output = Output::new();
    output.put("no newline at the end");
}
