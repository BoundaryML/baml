//! Readers, and extension traits of them.

use std::io::{BufRead, BufReader, Read};
/// Like `bstr::io::BufReadExt`.
trait Records: std::io::BufRead {
    fn each_record(
        &mut self,
        end: u8,
        mut f: impl FnMut(&[u8]) -> std::io::Result<bool>,
    ) -> std::io::Result<()>
    where
        Self: Sized,
    {
        let mut record = vec![];
        loop {
            record.clear();
            if self.read_until(end, &mut record)? == 0 || !f(&record)? {
                return Ok(());
            }
        }
    }
}

impl<B: std::io::BufRead> Records for B {}

fn lengths<R: std::io::Read>(from: R) -> std::io::Result<Vec<usize>> {
    let mut out = vec![];
    std::io::BufReader::new(from).each_record(b';', |r| {
        out.push(r.len());
        Ok(out.len() < 3)
    })?;
    Ok(out)
}

struct Text(Vec<u8>);

impl std::io::Read for Text {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.0.len().min(buf.len()).min(2);
        buf[..n].copy_from_slice(&self.0[..n]);
        self.0.drain(..n);
        Ok(n)
    }
}

#[test]
fn extension_traits_of_readers() {
    assert_eq!(lengths(Text(b"a;bcd;;e;".to_vec())).unwrap(), [2, 4, 1]);
    assert_eq!(lengths(std::io::empty()).unwrap(), []);
}

/// Like `encoding_rs_io::util::read_full`.
fn read_full<R: std::io::Read>(mut from: R, mut buf: &mut [u8]) -> std::io::Result<usize> {
    let mut nread = 0;
    while !buf.is_empty() {
        match from.read(buf) {
            Ok(0) => break,
            Ok(n) => {
                nread += n;
                let tmp = buf;
                buf = &mut tmp[n..];
            }
            Err(e) => return Err(e),
        }
    }
    Ok(nread)
}

/// Like `grep_searcher::line_buffer::replace_bytes`.
fn replace_bytes(mut bytes: &mut [u8], from: u8, to: u8) -> usize {
    let mut count = 0;
    while let Some(i) = bytes.iter().position(|b| *b == from) {
        bytes[i] = to;
        bytes = &mut bytes[i + 1..];
        count += 1;
        while bytes.get(0) == Some(&from) {
            bytes[0] = to;
            bytes = &mut bytes[1..];
            count += 1;
        }
    }
    count
}

fn middle_of(xs: &mut [u8]) {
    let part = &mut xs[1..5];
    part[0] = 10;
    let inner = &mut part[2..];
    inner[1] = 20;
    inner.copy_from_slice(&[7, 8]);
    inner[0] += 1;
    part[1] = 30;
}

#[test]
fn parts_of_parts() {
    let mut buf = [0; 8];
    assert_eq!(read_full(Text(b"abcdef".to_vec()), &mut buf[1..]).unwrap(), 6);
    assert_eq!(&buf, b"\0abcdef\0");
    assert_eq!(read_full(Text(b"xyz".to_vec()), &mut buf[..2]).unwrap(), 2);
    assert_eq!(&buf, b"xybcdef\0");
    let mut bytes = b"a..b.c...".to_vec();
    assert_eq!(replace_bytes(&mut bytes, b'.', b'-'), 6);
    assert_eq!(bytes, b"a--b-c---");
    let mut xs = [1, 2, 3, 4, 5, 6];
    middle_of(&mut xs);
    assert_eq!(xs, [1, 10, 30, 8, 8, 6]);
}

/// Like the `Read` of a decoder with a small buffer of its own.
fn fill(from: &[u8], to: &mut [u8]) -> usize {
    let mut count = 0;
    for (src, dst) in from.iter().zip(to) {
        *dst = *src;
        count += 1;
    }
    count
}

fn swap_all(a: &mut [u8], b: &mut [u8]) {
    for (x, y) in a.iter_mut().zip(b.iter_mut()) {
        let old = *x;
        *x = *y;
        *y = old;
    }
}

#[test]
fn writes_to_zipped_items() {
    let mut to = [0; 4];
    assert_eq!((fill(b"ab", &mut to), to), (2, [97, 98, 0, 0]));
    assert_eq!((fill(b"xyz", &mut to[2..]), to), (2, [97, 98, 120, 121]));
    let (mut a, mut b) = ([1, 2], [3, 4, 5]);
    swap_all(&mut a, &mut b);
    assert_eq!((a, b), ([3, 4], [1, 2, 5]));
}

fn total<R: Read>(mut from: R) -> std::io::Result<Vec<usize>> {
    let mut buf = [0; 4];
    let mut reads = vec![];
    loop {
        let n = from.read(&mut buf)?;
        if n == 0 {
            return Ok(reads);
        }
        reads.push(n + buf[0] as usize * 10);
    }
}

fn limited<R: Read>(from: R, limit: u64) -> std::io::Result<Vec<u8>> {
    let mut out = vec![9];
    from.take(limit).read_to_end(&mut out)?;
    Ok(out)
}

fn second_line<R: BufRead>(mut from: R) -> std::io::Result<Vec<u8>> {
    let mut line = vec![];
    from.read_until(b'\n', &mut line)?;
    line.clear();
    from.read_until(b'\n', &mut line)?;
    Ok(line)
}

#[test]
fn slices_are_readers() {
    let bytes = vec![1, 2, 3, 4, 5, 6, 7];
    assert_eq!(total(&bytes[..]).unwrap(), [14, 53]);
    assert_eq!(total((&bytes[1..]).take(5)).unwrap(), [24, 61]);
    assert_eq!(total(BufReader::new(&bytes[..3])).unwrap(), [13]);
    assert_eq!(limited(&bytes[..], 3).unwrap(), [9, 1, 2, 3]);
    assert_eq!(limited(Text(bytes.clone()), 0).unwrap(), [9]);
    assert_eq!(limited(Text(bytes.clone()), 100).unwrap().len(), 8);
    assert_eq!(second_line(&b"ab\ncd\nef"[..]).unwrap(), b"cd\n");
    assert_eq!(second_line(&b"ab"[..]).unwrap(), b"");
    assert_eq!(bytes.len(), 7);
}

/// Like the searcher, which reads from a `dyn Read` through adapters.
fn all_of(from: &mut dyn Read, limit: u64) -> std::io::Result<Vec<u8>> {
    let mut out = vec![];
    from.take(limit).read_to_end(&mut out)?;
    Ok(out)
}

fn erased<R: Read>(mut from: R) -> std::io::Result<Vec<u8>> {
    all_of(&mut from, 4)
}

fn lines_of(from: Box<dyn Read>) -> Vec<String> {
    BufReader::new(from).lines().map(|l| l.unwrap()).collect()
}

fn counted(from: &mut dyn Read) -> std::io::Result<Vec<usize>> {
    total(from)
}

#[test]
fn erased_readers() {
    let bytes = vec![1, 2, 3, 4, 5, 6];
    assert_eq!(erased(&bytes[1..]).unwrap(), [2, 3, 4, 5]);
    assert_eq!(erased(Text(bytes.clone())).unwrap(), [1, 2, 3, 4]);
    let mut text = Text(bytes.clone());
    assert_eq!(counted(&mut text).unwrap(), [12, 32, 52]);
    assert_eq!(lines_of(Box::new(Text(b"a\nb".to_vec()))), ["a", "b"]);
}
