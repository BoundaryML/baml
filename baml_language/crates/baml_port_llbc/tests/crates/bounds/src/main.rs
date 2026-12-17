//! Calls generic functions of another crate, some of whose bounds are unused.

use sinks::{Matcher, Printer, Sink};
use std::path::Path;

struct Word(&'static str);

impl Matcher for Word {
    fn find(&self, text: &str) -> Option<usize> {
        text.find(self.0)
    }
}

fn show<M: Matcher, W: ToString>(sink: Sink<'_, M, W>, text: &str) {
    println!("{:?} {:?}", sink.path, sink.matcher.find(text));
    for w in &sink.printer.out {
        println!("{}", w.to_string());
    }
}

fn main() {
    let word = Word("b");
    let mut numbers = Printer { out: vec![1, 2] };
    show(numbers.sink_with_path(&word, "dir/a"), "ab");
    show(numbers.sink_with_path(word, Path::new("c")), "a");
    let mut texts = Printer { out: vec!["x"] };
    show(texts.sink_with_path(Word("z"), &"d".to_owned()), "xyz");
    let file = std::fs::File::open("/dev/null").unwrap();
    println!("{}", unsafe { sinks::is_open(&file) });
}
