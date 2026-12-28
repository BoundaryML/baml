//! Calls generic functions of another crate, some of whose bounds are unused.

use sinks::{Matcher, Printer, Sink, Stream};
use std::io::{Read, Write};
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

/// Takes what is written, and gives nothing to read.
struct Buf(Vec<u8>);

impl Read for Buf {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        Ok(0)
    }
}

impl Write for Buf {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn put<W: Write>(w: &mut W) -> std::io::Result<()> {
    w.write_all(b"hi")?;
    w.flush()
}

fn main() {
    let mut stream = Stream::Plain(Buf(vec![]));
    println!("{:?}", put(&mut stream));
    let Stream::Plain(inner) = stream;
    println!("{:?}", inner.0);
    socket();
    let word = Word("b");
    let mut numbers = Printer { out: vec![1, 2] };
    show(numbers.sink_with_path(&word, "dir/a"), "ab");
    show(numbers.sink_with_path(word, Path::new("c")), "a");
    let mut texts = Printer { out: vec!["x"] };
    show(texts.sink_with_path(Word("z"), &"d".to_owned()), "xyz");
    let file = std::fs::File::open("/dev/null").unwrap();
    println!("{}", unsafe { sinks::is_open(&file) });
}

/// Stays in Rust with its copy of `put`, as BAML has no socket.
fn socket() {
    let (a, mut b) = std::os::unix::net::UnixStream::pair().unwrap();
    let mut socket = Stream::Plain(a);
    println!("{:?}", put(&mut socket));
    let mut got = [0u8; 2];
    b.read_exact(&mut got).unwrap();
    println!("{got:?}");
}
