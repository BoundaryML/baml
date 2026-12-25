//! Functions that stay in Rust and change a struct BAML holds.

use std::io::{BufRead, Cursor, Seek, SeekFrom};

#[derive(Debug, Default)]
struct Totals {
    reads: usize,
    failures: usize,
}

#[derive(Debug, Default)]
struct State {
    line: Vec<u8>,
    names: Vec<String>,
    totals: Totals,
    last: Option<String>,
}

/// Returns a value next to the new contents.
fn read(state: &mut State, text: &str) -> usize {
    Cursor::new(text.as_bytes())
        .read_until(b'\n', &mut state.line)
        .unwrap_or(0)
}

/// Changes the struct whether it returns a value or an error.
fn seek(state: &mut State, by: i64) -> Result<u64, String> {
    match Cursor::new(b"abc").seek(SeekFrom::Current(by)) {
        Ok(at) => {
            state.totals.reads += 1;
            state.names.push(format!("at {at}"));
            Ok(at)
        }
        Err(_) => {
            state.totals.failures += 1;
            state.last = Some(format!("no {by}"));
            Err(format!("can't seek by {by}"))
        }
    }
}

/// Returns nothing or an error.
fn check(state: &mut State, by: i64) -> Result<(), String> {
    match Cursor::new(b"abc").seek(SeekFrom::Current(by)) {
        Ok(_) => Ok(()),
        Err(_) => {
            state.totals.failures += 10;
            Err(format!("bad {by}"))
        }
    }
}

/// Hands back the struct it changes.
fn named<'s>(state: &'s mut State, name: &str) -> &'s mut State {
    match Cursor::new(name.as_bytes()).seek(SeekFrom::Start(1)) {
        Ok(at) => {
            state.names.push(format!("{name}{at}"));
            state
        }
        Err(_) => state,
    }
}

fn run(state: &mut State, steps: &[i64]) -> Result<u64, String> {
    let mut total = 0;
    for by in steps {
        check(state, *by)?;
        total += seek(state, *by)?;
    }
    Ok(total)
}

fn show(state: &State) {
    println!(
        "{:?} {:?} {} {} {:?}",
        state.line, state.names, state.totals.reads, state.totals.failures, state.last
    );
}

fn report(result: Result<u64, String>) {
    match result {
        Ok(n) => println!("{n}"),
        Err(e) => println!("failed: {e}"),
    }
}

fn main() {
    let mut state = State::default();
    println!("{}", read(&mut state, "one\ntwo"));
    show(&state);
    report(run(&mut state, &[1, 2]));
    show(&state);
    report(seek(&mut state, -4));
    show(&state);
    report(run(&mut state, &[3, -1, 2]));
    named(&mut state, "x").totals.reads += 5;
    named(named(&mut state, "y"), "z");
    show(&state);
}
