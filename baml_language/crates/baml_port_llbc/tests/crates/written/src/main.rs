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
}
