//! `?` from one error type to another that holds any error, as `anyhow` does.

use facade::globs::{self, GlobError, Globs, GlobsBuilder};

/// `anyhow::Error`: BAML can't hold it, so it is a handle.
pub struct AnyError {
    inner: Box<dyn std::error::Error + Send + Sync>,
}

impl<E> From<E> for AnyError
where
    E: std::error::Error + Send + Sync + 'static,
{
    fn from(err: E) -> AnyError {
        AnyError {
            inner: Box::new(err),
        }
    }
}

impl std::fmt::Display for AnyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.inner)
    }
}

/// Keeps what it is given with the error, as `anyhow::Context` does.
trait Context {
    fn context<C>(self, context: C) -> AnyError
    where
        C: std::fmt::Display + Send + Sync + 'static;
}

impl Context for GlobError {
    fn context<C>(self, context: C) -> AnyError
    where
        C: std::fmt::Display + Send + Sync + 'static,
    {
        AnyError {
            inner: format!("{context}: {self}").into(),
        }
    }
}

/// Holds what BAML can't, and a name for as long as the program runs.
struct Named {
    name: &'static str,
    inner: Box<dyn std::any::Any + Send>,
}

impl Named {
    fn new(name: &'static str, n: u32) -> Named {
        Named {
            name,
            inner: Box::new(n),
        }
    }

    fn describe(&self) -> String {
        format!("{}={:?}", self.name, self.inner.downcast_ref::<u32>())
    }
}

fn checked_size(text: &str) -> Result<u64, AnyError> {
    match size(text) {
        Ok(n) => Ok(n),
        Err(err) if text.is_empty() => Err(err.context("no size")),
        Err(err) => Err(err.context(format!("bad size {text}"))),
    }
}

enum Change {
    Clear { name: String },
    Add { def: String },
}

fn types(changes: &[Change]) -> Result<Globs, AnyError> {
    let mut builder = GlobsBuilder::new();
    for change in changes.iter() {
        match *change {
            Change::Clear { ref name } => {
                builder.clear(name);
            }
            Change::Add { ref def } => {
                builder.add(def)?;
            }
        }
    }
    Ok(builder.build()?)
}

fn globs(names: &[String], more: &[String]) -> Result<Globs, AnyError> {
    if names.is_empty() && more.is_empty() {
        return Ok(Globs::empty());
    }
    let mut builder = GlobsBuilder::new();
    for name in names.iter() {
        builder.add(name)?;
    }
    for name in more.iter() {
        builder.add(&name)?;
    }
    Ok(builder.build()?)
}

/// A size such as `10K`, as a count of bytes.
fn size(text: &str) -> Result<u64, GlobError> {
    let digits = text.strip_suffix('K').unwrap_or(text);
    let n = digits.parse::<u64>().map_err(|_| GlobError::Bad {
        glob: text.to_string(),
        at: digits.len(),
    })?;
    Ok(if digits.len() < text.len() {
        n * 1024
    } else {
        n
    })
}

struct Limits {
    file: Option<u64>,
    dfa: Option<usize>,
}

fn limit(limits: &mut Limits, name: &str, text: &str) -> Result<(), AnyError> {
    let n = size(text)?;
    if name == "file" {
        limits.file = Some(n);
    } else {
        limits.dfa = Some(usize::try_from(n)?);
    }
    Ok(())
}

/// Holds what BAML can't between its two calls.
fn counted(text: &str) -> Result<usize, AnyError> {
    let count = globs::count(&mut globs::lines(text)?);
    if count > 2 {
        return Ok(2);
    }
    Ok(count)
}

/// Its outline takes a type of a crate this one does not depend on.
fn add_lines(builder: &mut GlobsBuilder, text: &str) -> Result<usize, AnyError> {
    let count = globs::add_each(builder, &mut globs::lines(text)?)?;
    if count > 2 {
        return Ok(2);
    }
    Ok(count)
}

fn show(name: &str, result: Result<Globs, AnyError>) {
    match result {
        Ok(globs) => println!("{name}: {} globs", globs.len()),
        Err(err) => println!("{name}: {err}"),
    }
}

fn add(def: &str) -> Change {
    Change::Add {
        def: def.to_string(),
    }
}

fn main() {
    let clear = Change::Clear {
        name: "*.rs".to_string(),
    };
    show("types", types(&[add("*.rs"), add("*.py"), clear]));
    show("bad type", types(&[add("*.[")]));
    show("no types", types(&[]));
    let name = |s: &str| s.to_string();
    show("globs", globs(&[name("a"), name("b")], &[name("c")]));
    show("no globs", globs(&[], &[]));
    show("bad glob", globs(&[name("a")], &[name("b[")]));
    for text in ["a", "a\nb\nc", ""] {
        match counted(text) {
            Ok(n) => println!("counted {n}"),
            Err(err) => println!("counted: {err}"),
        }
    }
    let mut builder = GlobsBuilder::new();
    for text in ["a\nb\nc", "", "d", "x["] {
        match add_lines(&mut builder, text) {
            Ok(n) => println!("added {n}"),
            Err(err) => println!("added: {err}"),
        }
    }
    show("lines", builder.build().map_err(|err| AnyError::from(err)));
    for text in ["3K", "", "y"] {
        match checked_size(text) {
            Ok(n) => println!("size {n}"),
            Err(err) => println!("{err}"),
        }
    }
    for name in ["one", "two", "one"] {
        println!("{}", Named::new(name, 4).describe());
    }
    let mut limits = Limits {
        file: None,
        dfa: None,
    };
    for (name, text) in [("file", "10K"), ("dfa", "7"), ("file", "x")] {
        if let Err(err) = limit(&mut limits, name, text) {
            println!("{name}: {err}");
        }
    }
    println!("{:?} {:?}", limits.file, limits.dfa);
}
