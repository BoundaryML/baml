//! A crate kept in Rust that calls the methods of the impl it is given.

pub struct Source {
    words: Vec<String>,
    at: usize,
}

impl Source {
    fn new(line: &str) -> Source {
        let words = line.split(' ').map(str::to_owned).collect();
        Source { words, at: 0 }
    }

    pub fn word(&mut self) -> Option<String> {
        let word = self.words.get(self.at).cloned();
        self.at += 1;
        word
    }

    pub fn each<F: FnMut(&str)>(&mut self, count: usize, mut f: F) {
        for _ in 0..count {
            if let Some(word) = self.word() {
                f(&word);
            }
        }
    }
}

pub trait Fill: Sized {
    fn build(source: &mut Source) -> Self;
    fn refill(&mut self, source: &mut Source);
}

pub fn parse<T: Fill>(line: &str) -> T {
    let mut source = Source::new(line);
    let mut value = T::build(&mut source);
    value.refill(&mut source);
    value
}

/// What only this crate sees inside.
pub struct Level(u32);

impl Level {
    pub fn new(level: u32) -> Level {
        Level(level)
    }

    pub fn raise(&mut self, more: u32) {
        self.0 += more;
    }

    pub fn get(&self) -> u32 {
        self.0
    }
}
