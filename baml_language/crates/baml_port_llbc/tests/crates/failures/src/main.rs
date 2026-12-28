//! A binary whose `main` fails with an error BAML only has a handle of, which
//! the entry point still shows as the Rust runtime does.

use std::fmt;

/// A number BAML has no type for.
union Bits {
    whole: u32,
    real: f32,
}

/// Holds a union, so it stays in Rust.
struct Failure {
    why: String,
    code: Bits,
}

impl Failure {
    fn new(why: String) -> Failure {
        Failure {
            why,
            code: Bits { real: 1.0 },
        }
    }
}

impl fmt::Debug for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // SAFETY: every `f32` is a `u32`.
        let code = unsafe { self.code.whole };
        write!(f, "Failure({:?}, {code:#x})", self.why)
    }
}

fn parse(arg: &str) -> Result<u32, Failure> {
    arg.parse()
        .map_err(|_| Failure::new(format!("not a number: {arg}")))
}

fn main() -> Result<(), Failure> {
    let more = std::env::var("FAILURES_MORE").unwrap_or("2".to_string());
    let total = parse("40")? + parse(&more)?;
    println!("{total}");
    Ok(())
}
