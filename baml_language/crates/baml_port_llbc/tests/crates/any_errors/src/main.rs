//! `anyhow::Error` and `dyn Error`, in BAML and across the boundary.

use std::error::Error;
use std::fmt;
use std::io;

use anyhow::{bail, ensure, Context};

#[derive(Debug)]
enum Failure {
    Parse(std::num::ParseIntError),
    Read(io::Error),
    Empty,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::Parse(_) => write!(f, "not a number"),
            Failure::Read(e) => write!(f, "can't read: {}", e.kind()),
            Failure::Empty => f.write_str("empty\nline"),
        }
    }
}

impl Error for Failure {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Failure::Parse(e) => Some(e),
            Failure::Read(e) => Some(e),
            Failure::Empty => None,
        }
    }
}

/// An error with no source of its own.
#[derive(Debug)]
struct Plain(u32);

impl fmt::Display for Plain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "plain {}", self.0)
    }
}

impl Error for Plain {}

fn parse(s: &str) -> Result<i32, Failure> {
    if s.is_empty() {
        return Err(Failure::Empty);
    }
    if s == "pipe" {
        let e = io::Error::new(io::ErrorKind::BrokenPipe, "pipe closed");
        return Err(Failure::Read(e));
    }
    s.parse().map_err(Failure::Parse)
}

fn small(n: i32) -> anyhow::Result<i32> {
    ensure!(n < 100, "{n} is too big");
    if n < 0 {
        bail!("negative");
    }
    if n == 7 {
        return Err(Plain(7).into());
    }
    Ok(n)
}

fn number(s: &str) -> anyhow::Result<i32> {
    let n = parse(s).with_context(|| format!("bad input {s:?}"))?;
    let n = small(n).context("bad number")?;
    Ok(n + 1)
}

fn first(xs: &[i32]) -> anyhow::Result<i32> {
    let x = xs.first().context("no items")?;
    Ok(*x)
}

/// Stays in Rust, so errors cross both ways.
fn twice(n: i32, e: anyhow::Error) -> anyhow::Result<i32> {
    let p: *const i32 = &n;
    // SAFETY: `p` points to `n`.
    let n = unsafe { *p };
    if n > 10 {
        return Err(e.context("over ten"));
    }
    Ok(n * 2)
}

fn is_broken_pipe(e: &anyhow::Error) -> bool {
    for cause in e.chain() {
        if let Some(e) = cause.downcast_ref::<io::Error>() {
            if e.kind() == io::ErrorKind::BrokenPipe {
                return true;
            }
        }
    }
    false
}

fn show(e: &anyhow::Error) {
    println!("{e}");
    println!("{e:#}");
    println!("{e:?}");
    println!("{} causes, pipe: {}", e.chain().count(), is_broken_pipe(e));
    println!("root: {}", e.root_cause());
}

fn depth(e: &dyn Error) -> usize {
    let mut n = 0;
    let mut at = e.source();
    while let Some(e) = at {
        n += 1;
        at = e.source();
    }
    n
}

fn main() {
    for s in ["5", "x", "", "pipe", "100", "-4", "7"] {
        match number(s) {
            Ok(n) => println!("{n}"),
            Err(e) => show(&e),
        }
    }
    match first(&[]) {
        Ok(n) => println!("{n}"),
        Err(e) => show(&e),
    }
    println!("{}", first(&[3]).unwrap_or(0));
    for s in ["pipe", "x"] {
        for n in [4, 40] {
            let e = number(s).expect_err("neither is a number");
            match twice(n, e) {
                Ok(n) => println!("{n}"),
                Err(e) => show(&e),
            }
        }
    }
    println!("{}", depth(&Failure::Empty));
    if let Err(e) = parse("y") {
        println!("{}", depth(&e));
    }
    let e = anyhow::anyhow!("alone");
    show(&e);
}
