use std::io::{self, Write};

struct Upper<W> {
    inner: W,
    flushed: u32,
}

impl<W: Write> Write for Upper<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = buf.len().min(3);
        let up = buf[..n].to_ascii_uppercase();
        self.inner.write_all(&up)?;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.flushed += 1;
        self.inner.flush()
    }
}

struct Full;

impl Write for Full {
    fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
        Ok(0)
    }
    fn flush(&mut self) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
    }
}

fn report<W: Write>(mut wtr: W, name: &str, n: u64) -> io::Result<()> {
    writeln!(wtr, "{name}: {n}")?;
    wtr.write_all(b"done")?;
    wtr.flush()
}

fn boxed(wtr: &mut dyn Write) -> io::Result<()> {
    write!(wtr, "boxed")
}

#[test]
fn writes_to_a_list() {
    let mut out = vec![];
    report(&mut out, "hits", 3).unwrap();
    assert_eq!(out, b"hits: 3\ndone");
    boxed(&mut out).unwrap();
    out.write_all(b"!").unwrap();
    write!(out, "{}", 1).unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), "hits: 3\ndoneboxed!1");
}

#[test]
fn writes_through_a_wrapper() {
    let mut up = Upper {
        inner: vec![],
        flushed: 0,
    };
    report(&mut up, "hits", 3).unwrap();
    assert_eq!(up.flushed, 1);
    assert_eq!(up.inner, b"HITS: 3\nDONE");
}

#[test]
fn reports_what_failed() {
    let err = write!(Full, "x").unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::WriteZero);
    let err = report(Full, "x", 1).unwrap_err();
    assert_eq!(err.to_string(), "failed to write whole buffer");
    assert_eq!(Full.flush().unwrap_err().kind(), io::ErrorKind::BrokenPipe);
    assert!(write!(Full, "").is_ok());
}

enum Stream {
    Plain(Vec<u8>),
    Loud(Upper<Vec<u8>>),
    Nowhere,
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match *self {
            Stream::Plain(ref mut w) => w.write(buf),
            Stream::Loud(ref mut w) => w.write(buf),
            Stream::Nowhere => Full.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match *self {
            Stream::Plain(ref mut w) => w.flush(),
            Stream::Loud(ref mut w) => w.flush(),
            Stream::Nowhere => Full.flush(),
        }
    }
}

impl Stream {
    fn print(&mut self, sep: &[u8], n: usize) -> io::Result<()> {
        self.write_all(sep)?;
        write!(self, "{n}")?;
        self.flush()
    }

    fn text(&self) -> String {
        match self {
            Stream::Plain(w) => String::from_utf8_lossy(w).into_owned(),
            Stream::Loud(w) => format!("{} {}", String::from_utf8_lossy(&w.inner), w.flushed),
            Stream::Nowhere => String::new(),
        }
    }
}

#[test]
fn writes_to_an_enum() {
    let mut plain = Stream::Plain(b"a".to_vec());
    plain.print(b"bc", 4).unwrap();
    assert_eq!(plain.text(), "abc4");
    let mut loud = Stream::Loud(Upper { inner: vec![], flushed: 0 });
    loud.print(b"bc", 5).unwrap();
    loud.write_all(b"d").unwrap();
    assert_eq!(loud.text(), "BC5D 1");
    let err = Stream::Nowhere.print(b"x", 1).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::WriteZero);
}

/// Takes what it is given and remembers how large each write was.
#[derive(Clone)]
struct Sizes(std::rc::Rc<std::cell::RefCell<Vec<usize>>>);

impl Write for Sizes {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().push(buf.len());
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.borrow_mut().push(0);
        Ok(())
    }
}

#[test]
fn buffered() {
    let sizes = Sizes(Default::default());
    let mut out = io::BufWriter::new(sizes.clone());
    out.write_all(b"abc").unwrap();
    write!(out, "{}", 12).unwrap();
    assert!(sizes.0.borrow().is_empty());
    out.flush().unwrap();
    assert_eq!(*sizes.0.borrow(), [5, 0]);
    out.write_all(b"x").unwrap();
    out.write_all(&[b'y'; 9000]).unwrap();
    assert_eq!(*sizes.0.borrow(), [5, 0, 1, 9000]);
}

#[test]
fn buffered_until_dropped() {
    let sizes = Sizes(Default::default());
    {
        let mut out = io::BufWriter::with_capacity(4, sizes.clone());
        out.write_all(b"ab").unwrap();
        out.write_all(b"cde").unwrap();
        assert_eq!(*sizes.0.borrow(), [2]);
    }
    assert_eq!(*sizes.0.borrow(), [2, 3]);
}

fn through(to: Box<dyn Write>) -> io::Result<()> {
    let mut out = io::BufWriter::new(to);
    out.write_all(b"abc")?;
    report(&mut out, "n", 1)
}

#[test]
fn buffered_objects() {
    let sizes = Sizes(Default::default());
    through(Box::new(sizes.clone())).unwrap();
    assert_eq!(*sizes.0.borrow(), [12, 0]);
}

/// Like `rg`'s searcher, which shares a buffered writer.
struct Shared<W: Write> {
    out: std::cell::RefCell<io::BufWriter<W>>,
}

#[test]
fn dropped_in_a_cell() {
    let sizes = Sizes(Default::default());
    {
        let shared = Shared { out: std::cell::RefCell::new(io::BufWriter::new(sizes.clone())) };
        shared.out.borrow_mut().write_all(b"abc").unwrap();
        assert!(sizes.0.borrow().is_empty());
    }
    assert_eq!(*sizes.0.borrow(), [3]);
}
