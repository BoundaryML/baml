//! Like a program whose options a derive of clap fills: the crate kept in
//! Rust is given the impls, and only it calls their methods. The options
//! hold a value of that crate, and cross with it when they are moved.

use source::{Fill, Level, Source};

enum Mode {
    Quiet,
    Loud(Level),
}

struct Options {
    name: String,
    mode: Mode,
}

impl Fill for Mode {
    fn build(source: &mut Source) -> Mode {
        match source.word().as_deref() {
            Some("loud") => Mode::Loud(Level::new(1)),
            _ => Mode::Quiet,
        }
    }

    // Stays in Rust, whole, for the closure it gives the crate kept there.
    fn refill(&mut self, source: &mut Source) {
        source.each(2, |word| self.raise(word.len() as u32));
    }
}

impl Mode {
    fn raise(&mut self, more: u32) {
        if let Mode::Loud(level) = self {
            level.raise(more);
        }
    }
}

impl Fill for Options {
    fn build(source: &mut Source) -> Options {
        let name = source.word().unwrap_or_default();
        Options {
            name,
            mode: Mode::build(source),
        }
    }

    fn refill(&mut self, source: &mut Source) {
        self.mode.refill(source);
    }
}

fn run(options: Options) -> String {
    match options.mode {
        Mode::Quiet => options.name,
        Mode::Loud(level) => shout(options.name, level),
    }
}

fn shout(name: String, level: Level) -> String {
    format!("{} at {}", name.to_uppercase(), level.get())
}

fn main() {
    println!("{}", run(source::parse("ada loud a bcd")));
    println!("{}", run(source::parse("bob soft a bcd")));
}
