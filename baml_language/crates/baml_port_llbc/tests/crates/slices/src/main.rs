//! Parts of a buffer that are only measured or searched, as ripgrep's
//! searcher does for each line it finds.

use memchr::memmem::{Finder, FinderRev};
use memchr::{memchr, memchr2, memchr3, memrchr, memrchr2, memrchr3};
use std::panic::catch_unwind;

struct Buffer {
    bytes: Vec<u8>,
    pos: usize,
    end: usize,
}

impl Buffer {
    fn rest(&self) -> &[u8] {
        &self.bytes[self.pos..self.end]
    }
}

struct Reader {
    buffer: Buffer,
}

impl Reader {
    fn rest(&self) -> &[u8] {
        self.buffer.rest()
    }
}

/// The line around `at..at`, with its terminator.
fn line(bytes: &[u8], at: usize) -> (usize, usize) {
    let start = memrchr(b'\n', &bytes[..at]).map_or(0, |i| i + 1);
    let end = memchr(b'\n', &bytes[at..]).map_or(bytes.len(), |i| at + i + 1);
    (start, end)
}

fn words(reader: &mut Reader) -> Vec<String> {
    let mut out = vec![];
    while reader.rest().len() > 0 {
        let rest = reader.rest();
        let end = memchr(b' ', rest).unwrap_or(rest.len());
        if !rest[..end].is_empty() {
            out.push(String::from_utf8_lossy(&rest[..end]).into_owned());
        }
        reader.buffer.pos += (end + 1).min(rest.len());
    }
    out
}

fn after(reader: &Reader, skipped: usize) -> usize {
    reader.rest()[skipped..].len()
}

/// Where needles are in parts of a haystack longer than the search looks at
/// without a table.
fn finds() {
    let mut hay = vec![b'a'; 3000];
    hay[2000..2004].copy_from_slice(b"abca");
    hay[2990..2993].copy_from_slice(b"abc");
    let mut needle = b"abc".to_vec();
    let finder = Finder::new(&needle).into_owned();
    needle[0] = b'z';
    let reverse = FinderRev::new(b"abc");
    println!("{:?} {:?}", finder.needle(), finder.clone().find(&hay));
    println!("{:?} {:?}", finder.find(&hay[2001..]), finder.find(&hay[2991..]));
    println!("{:?} {:?}", finder.find(&hay[1990..2002]), finder.find(&hay[1990..2003]));
    println!("{:?} {:?}", reverse.rfind(&hay), reverse.rfind(&hay[..2900]));
    println!("{:?} {:?}", Finder::new("").find(b"xy"), FinderRev::new("").rfind(b"xy"));
    println!("{:?} {:?}", Finder::new("xyz").find(b"xy"), reverse.rfind(b"ab"));
    println!("{:?} {:?}", memchr2(b'b', b'c', &hay[5..]), memchr3(b'x', b'c', b'y', &hay));
    println!("{:?} {:?}", memrchr2(b'b', b'c', &hay[..2500]), memrchr3(b'x', b'q', b'y', &hay));
}

fn main() {
    finds();
    let text = b"one\ntwo three\n\nfour";
    for at in [0, 3, 4, 8, 13, 14, 15, text.len()] {
        let (start, end) = line(text, at);
        println!("{at}: {start}..{end} {:?}", String::from_utf8_lossy(&text[start..end]));
    }
    let bytes = b"xx some  words here yy".to_vec();
    let end = bytes.len() - 3;
    let mut reader = Reader { buffer: Buffer { bytes, pos: 3, end } };
    println!("{} {}", after(&reader, 5), after(&reader, 16));
    println!("{:?}", memchr(b'y', reader.rest()));
    println!("{:?}", words(&mut reader));
    std::panic::set_hook(Box::new(|_| {}));
    let past = catch_unwind(|| line(b"ab", 3));
    let long = catch_unwind(|| {
        let bytes = b"abcd".to_vec();
        after(&Reader { buffer: Buffer { bytes, pos: 1, end: 3 } }, 3)
    });
    println!("{} {}", past.is_err(), long.is_err());
}
