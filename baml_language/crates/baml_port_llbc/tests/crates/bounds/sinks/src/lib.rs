//! Generic functions with bounds that their bodies do not use, which only
//! this crate can tell.

use std::os::fd::{AsRawFd, RawFd};
use std::path::Path;

pub trait Matcher {
    fn find(&self, text: &str) -> Option<usize>;
}

impl<M: Matcher> Matcher for &M {
    fn find(&self, text: &str) -> Option<usize> {
        (*self).find(text)
    }
}

pub struct Printer<W> {
    pub out: Vec<W>,
}

pub struct Sink<'p, M, W> {
    pub matcher: M,
    pub path: Option<String>,
    pub printer: &'p mut Printer<W>,
}

impl<W> Printer<W> {
    pub fn sink_with_path<'p, M, P>(&'p mut self, matcher: M, path: &P) -> Sink<'p, M, W>
    where
        M: Matcher,
        P: ?Sized + AsRef<Path>,
    {
        let path = path.as_ref().to_str().map(str::to_owned);
        Sink {
            matcher,
            path,
            printer: self,
        }
    }
}

/// Like `memmap2::MmapAsRawDesc`.
pub trait AsDesc {
    fn desc(&self) -> Desc;
}

pub struct Desc(pub RawFd);

impl<T: AsRawFd> AsDesc for &T {
    fn desc(&self) -> Desc {
        Desc(self.as_raw_fd())
    }
}

/// Like `memmap2::Mmap::map`: marked unsafe, with nothing unsafe in it.
pub unsafe fn is_open<T: AsDesc>(file: T) -> bool {
    file.desc().0 >= 0
}

/// Like `tungstenite::stream::MaybeTlsStream`: bounds on the type, which an
/// impl repeats and its methods use only some of.
pub enum Stream<S: std::io::Read + std::io::Write> {
    Plain(S),
}

impl<S: std::io::Read + std::io::Write> std::io::Write for Stream<S> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Stream::Plain(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Stream::Plain(s) => s.flush(),
        }
    }
}
