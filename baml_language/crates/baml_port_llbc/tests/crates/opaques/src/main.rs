//! A binary that fails with the error of a crate kept in Rust and not
//! translated, and passes that crate's types between its functions.

use locker::{Fault, Grade, Scratch, Sealed, Tally};
use std::rc::Rc;

#[derive(Debug)]
struct Odd(u32);

impl std::fmt::Display for Odd {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} is odd", self.0)
    }
}

impl std::error::Error for Odd {}

/// The `?` converts an error of std into the crate's.
fn parse(arg: &str) -> Result<u32, Fault> {
    Ok(arg.parse::<u32>()?)
}

/// The `?` converts an error of this crate into the other's.
fn halved(n: u32) -> Result<u32, Fault> {
    if n % 2 == 1 {
        Err(Odd(n))?;
    }
    Ok(n / 2)
}

fn tallied(name: &str, counts: &[u32]) -> Tally {
    let mut tally = Tally::new(name);
    for count in counts {
        tally = tally.with(*count);
    }
    tally.note(1);
    tally
}

fn within(tally: Tally, most: u32) -> Result<u32, Fault> {
    let tally = tally.checked(most)?;
    Ok(tally.total())
}

/// A `Scratch` is no handle, so what holds one stays in Rust.
fn scratched(cells: &[u32]) -> u32 {
    let scratch = Scratch::new();
    for cell in cells {
        scratch.push(*cell);
    }
    scratch.sum()
}

fn seal(text: &str) -> Sealed<String> {
    Sealed::new(text.to_owned())
}

fn opened(mut sealed: Sealed<String>) -> (String, u32) {
    let size = sealed.peek().len() + sealed.peek().len();
    let (text, opened) = sealed.open();
    (format!("{text}/{size}"), opened)
}

/// A `Sealed` holds what it is of, so one of an `Rc` is no handle either.
fn shared(text: &str) -> Sealed<Rc<str>> {
    Sealed::new(Rc::from(text))
}

fn both(text: &str) -> usize {
    let mut shared = shared(text);
    let again = Rc::clone(shared.peek());
    Rc::strong_count(&again) + shared.open().0.len()
}

/// Two handles are compared by what they hold, which only Rust sees.
fn graded(points: u16, others: u16) -> bool {
    Grade::of(points) == Grade::of(others)
}

fn describe(fault: &Fault) -> String {
    format!("{fault} [{fault:?}] {}", fault.code())
}

fn main() -> Result<(), Fault> {
    let more = std::env::var("OPAQUES_MORE").unwrap_or("2".to_string());
    println!("{}", parse("40")? + halved(4)?);
    for bad in ["x", "7"] {
        match parse(bad).and_then(halved) {
            Ok(n) => println!("{n}"),
            Err(fault) => println!("{}", describe(&fault)),
        }
    }
    let tally = tallied("first", &[1, 2, 3]);
    println!("{}", tally.total());
    println!("{:?}", within(tally, 10).ok());
    match within(tallied("second", &[20]), 10) {
        Ok(total) => println!("{total}"),
        Err(fault) => println!("{}", describe(&fault)),
    }
    println!("{} {}", graded(41, 49), graded(41, 51));
    println!("{}", scratched(&[4, 5]));
    println!("{:?} {}", opened(seal("abc")), both("abcd"));
    println!("{}", parse(&more)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses() -> Result<(), Fault> {
        assert_eq!(parse("12")?, 12);
        assert_eq!(parse("x").unwrap_err().code(), 1);
        Ok(())
    }

    #[test]
    fn checks_a_tally() -> Result<(), Fault> {
        assert_eq!(within(tallied("small", &[2]), 5)?, 3);
        let fault = within(tallied("large", &[9]), 5).unwrap_err();
        assert_eq!(fault.to_string(), "fault 2: large is over 5");
        Ok(())
    }
}
