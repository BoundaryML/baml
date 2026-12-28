//! Statements left in Rust that write to values BAML holds copies of: what
//! they wrote is there after them, however they ended.

use std::io::{Cursor, Seek, SeekFrom};

/// Holds a reader, so it crosses to BAML as a handle.
struct Reader {
    inner: Cursor<Vec<u8>>,
}

impl Reader {
    fn new(text: &str) -> Reader {
        Reader {
            inner: Cursor::new(text.as_bytes().to_vec()),
        }
    }
}

#[derive(Default)]
struct Tally {
    seen: u64,
    names: Vec<String>,
}

/// Writes through a `&mut` the function was given.
fn tally_after(tally: &mut Tally, text: &str, by: u64) -> u64 {
    let mut reader = Reader::new(text);
    tally.seen += reader.inner.seek(SeekFrom::Start(by)).unwrap_or(0);
    tally.seen * 2
}

/// Writes, then fails: the caller has what was written before the error.
fn tally_or_fail(tally: &mut Tally, text: &str, by: i64) -> std::io::Result<u64> {
    let mut reader = Reader::new(text);
    match reader.inner.seek(SeekFrom::Start(1)) {
        Ok(at) => {
            tally.seen += at;
            tally.seen += reader.inner.seek(SeekFrom::Current(by))?;
        }
        Err(error) => return Err(error),
    }
    Ok(tally.seen + 1)
}

/// Writes, then may return from the function.
fn tally_until(tally: &mut Tally, text: &str, by: u64) -> u64 {
    let mut reader = Reader::new(text);
    if reader.inner.seek(SeekFrom::Start(by)).unwrap_or(0) > 2 {
        tally.seen += reader.inner.position();
        return tally.seen;
    }
    tally.names.push(text.to_string());
    tally.seen + 100
}

/// Writes, then may leave a function that returns nothing.
fn tally_some(tally: &mut Tally, text: &str, by: u64) {
    let mut reader = Reader::new(text);
    if reader.inner.seek(SeekFrom::Start(by)).unwrap_or(0) > 2 {
        tally.seen += reader.inner.position();
        return;
    }
    tally.names.push(text.to_string());
}

/// A struct of the function's own, borrowed by a statement in Rust.
fn own_tally(text: &str) -> String {
    let mut tally = Tally::default();
    tally.names.push("first".to_string());
    let mut reader = Reader::new(text);
    let filled = reader.inner.seek(SeekFrom::End(0)).map(|size| tally.seen += size);
    format!("{} {} {:?}", tally.seen, tally.names.join("+"), filled.is_ok())
}

/// Sets a local that is a handle, beside what it wrote.
fn second_reader(tally: &mut Tally, text: &str) -> u64 {
    let mut reader = Reader::new(text);
    let mut rest = Reader {
        inner: Cursor::new(vec![0; {
            tally.seen += 1;
            reader.inner.seek(SeekFrom::End(0)).unwrap_or(0) as usize
        }]),
    };
    tally.seen + rest.inner.seek(SeekFrom::End(0)).unwrap_or(0)
}

/// A part of a struct of the function's own is assigned in Rust.
fn own_part(text: &str, by: u64) -> u64 {
    let mut tally = Tally::default();
    tally.names.push(text.to_string());
    let mut reader = Reader::new(text);
    tally.seen = reader.inner.seek(SeekFrom::Start(by)).unwrap_or(0);
    tally.seen + tally.names.len() as u64
}

fn note(reader: &mut Reader, found: &mut Option<Tally>, by: i64) -> std::io::Result<()> {
    let found = found.insert(Tally::default());
    found.seen = 5;
    found.seen += reader.inner.seek(SeekFrom::Current(by))?;
    Ok(())
}

/// A local that is no struct, borrowed by a statement in Rust that sets a
/// `Result` the rest reads.
fn noted(text: &str, by: i64) -> String {
    let mut found = None;
    let mut reader = Reader::new(text);
    let result = note(&mut reader, &mut found, by);
    let seen = found.map_or(0, |tally| tally.seen);
    match result {
        Ok(()) => format!("ok {seen}"),
        Err(error) => format!("{} {seen}", error.kind()),
    }
}

/// A `Result` with a value, set in Rust.
fn byte_at(text: &str, by: i64) -> String {
    let mut reader = Reader::new(text);
    let at = reader.inner.seek(SeekFrom::Current(by));
    let size = text.len();
    match at {
        Ok(at) => format!("{at} of {size}"),
        Err(error) => format!("{} of {size}", error.kind()),
    }
}

/// A list of structs of the function's own, borrowed by a statement in
/// Rust.
fn own_list(text: &str) -> usize {
    let mut tallies = vec![Tally::default()];
    let mut reader = Reader::new(text);
    let at = reader.inner.seek(SeekFrom::End(0)).unwrap_or(0);
    grow(&mut reader, &mut tallies, at);
    tallies.len() * 10 + tallies[0].seen as usize
}

fn grow(reader: &mut Reader, tallies: &mut Vec<Tally>, at: u64) {
    tallies[0].seen = reader.inner.position() - at + 3;
    tallies.push(Tally::default());
}

struct Limits {
    most: u64,
    name: String,
}

struct Kept {
    path: Option<String>,
}

/// Owns a handle, so statements can't take it whole: they borrow the fields
/// they use, each apart from the others.
struct Options {
    limits: Limits,
    names: Vec<String>,
    path: Option<String>,
    kept: Kept,
    reader: Reader,
    loud: bool,
}

/// Stays in Rust, and writes what it is lent before it may fail.
fn start(
    limits: &Limits,
    extra: &[u64],
    names: &mut Vec<String>,
    path: &mut Option<String>,
    kept: &mut Option<String>,
) -> std::io::Result<u64> {
    names.push(limits.name.clone());
    *path = Some(names.join("/"));
    let mut reader = Reader::new(&limits.name);
    let end = reader.inner.seek(SeekFrom::End(0))?;
    if end + extra.len() as u64 > limits.most {
        return Err(std::io::Error::other(format!("{end} is past {}", limits.most)));
    }
    *kept = path.take();
    Ok(end)
}

/// The statements that call `start` borrow four fields, three to write; the
/// `&[]` they pass is made ahead of them. Those after read what was written,
/// and the last run to the end of the function.
fn started(mut options: Options, by: u64) -> std::io::Result<String> {
    let total = by + options.limits.most;
    let end = start(
        &options.limits,
        &[],
        &mut options.names,
        &mut options.path,
        &mut options.kept.path,
    )?;
    let names = options.names.join("+");
    let loud = options.loud;
    let mut reader = options.reader;
    let at = reader.inner.seek(SeekFrom::Start(by))?;
    let size = reader.inner.seek(SeekFrom::End(0))?;
    Ok(format!(
        "{total} {end} {names} {loud} {at}/{size} {:?} {:?}",
        options.path, options.kept.path
    ))
}

/// What `start` wrote before it failed is in the fields after it.
fn start_or_show(mut options: Options) -> String {
    let before = options.names.len();
    let result = start(
        &options.limits,
        &[1, 2],
        &mut options.names,
        &mut options.path,
        &mut options.kept.path,
    );
    format!(
        "{before}->{} {:?} {:?} {:?}",
        options.names.len(),
        result.ok(),
        options.path,
        options.kept.path
    )
}

struct Parts {
    limits: Limits,
    names: Vec<String>,
    path: Option<String>,
    reader: Reader,
    loud: bool,
}

/// The statements left in Rust move a part of what the function owns, so
/// they are all that follows, to its end.
fn ended(parts: Parts, by: u64) -> String {
    let count = parts.names.len() as u64 + by;
    let size = {
        let mut inner = parts.reader.inner;
        inner.seek(SeekFrom::End(0)).unwrap_or(0)
    };
    let name = parts.limits.name;
    let most = parts.limits.most;
    let names = parts.names;
    let path = parts.path;
    let loud = parts.loud;
    format!("{count} {size} {name} {most} {names:?} {path:?} {loud}")
}

/// A file BAML holds is lent to the statements left in Rust.
fn file_end(path: &str) -> std::io::Result<u64> {
    let mut file = std::fs::File::open(path)?;
    let named = path.len() as u64;
    let end = file.seek(SeekFrom::End(0))?;
    Ok(end + named)
}

/// The first `?` after an `if` that returns: its call is in one block, and
/// what its error does starts another, a loop that runs once.
fn checked(mut options: Options, by: u64) -> std::io::Result<String> {
    if by > 100 {
        return Err(std::io::Error::other("too far"));
    };
    let end = start(
        &options.limits,
        &[by],
        &mut options.names,
        &mut options.path,
        &mut options.kept.path,
    )?;
    let mut reader = options.reader;
    let at = reader.inner.seek(SeekFrom::Start(by))?;
    let names = options.names;
    Ok(format!("{end} {at} {names:?} {:?}", options.kept.path))
}

fn options(name: &str, most: u64) -> Options {
    Options {
        limits: Limits {
            most,
            name: name.to_string(),
        },
        names: vec!["first".to_string()],
        path: None,
        kept: Kept { path: None },
        reader: Reader::new("options"),
        loud: most > 4,
    }
}

fn main() {
    let mut tally = Tally::default();
    tally.seen = 1;
    println!("{} {}", tally_after(&mut tally, "four", 3), tally.seen);
    println!("{:?} {}", tally_or_fail(&mut tally, "four", 2).ok(), tally.seen);
    println!("{:?} {}", tally_or_fail(&mut tally, "four", -9).ok(), tally.seen);
    println!("{} {}", tally_until(&mut tally, "four", 3), tally.seen);
    println!("{} {}", tally_until(&mut tally, "four", 1), tally.seen);
    tally_some(&mut tally, "five", 4);
    println!("{} {}", tally.seen, tally.names.join("+"));
    tally_some(&mut tally, "six", 0);
    println!("{} {}", tally.seen, tally.names.join("+"));
    println!("{} {}", second_reader(&mut tally, "seven"), tally.seen);
    println!("{}", own_tally("some text"));
    println!("{}", own_part("some", 3));
    println!("{} {}", noted("text", 2), noted("text", -2));
    println!("{} {}", byte_at("text", 1), byte_at("text", -9));
    println!("{}", own_list("list"));
    println!("{:?}", started(options("name", 9), 2).ok());
    println!("{:?}", started(options("longer", 5), 3).ok());
    println!("{}", start_or_show(options("name", 9)));
    println!("{}", start_or_show(options("longer", 5)));
    println!("{:?}", checked(options("name", 9), 2).ok());
    println!("{:?}", checked(options("name", 9), 200).map_err(|e| e.to_string()));
    println!("{:?}", checked(options("longer", 5), 2).map_err(|e| e.to_string()));
    let parts = Parts {
        limits: Limits {
            most: 3,
            name: "parts".to_string(),
        },
        names: vec!["one".to_string()],
        path: Some("path".to_string()),
        reader: Reader::new("parts"),
        loud: true,
    };
    println!("{}", ended(parts, 2));
    println!("{:?}", file_end("/dev/null").ok());
    println!("{:?}", file_end("/no/such/file").ok());
}
