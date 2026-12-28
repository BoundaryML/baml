//! Locals declared with no value and given one in a branch of a statement
//! that stays in Rust: the outline of the statement declares them.

use std::io::Write;

fn shown(loud: bool, text: &str) -> std::io::Result<()> {
    let label = if loud { "loud" } else { "soft" };
    let mut plain;
    let mut lined;
    let writer: &mut dyn Write = if loud {
        lined = std::io::LineWriter::new(std::io::stdout().lock());
        &mut lined
    } else {
        plain = std::io::stdout().lock();
        &mut plain
    };
    writeln!(writer, "{label}: {text}")
}

fn main() {
    shown(true, "one").unwrap();
    shown(false, "two").unwrap();
}
