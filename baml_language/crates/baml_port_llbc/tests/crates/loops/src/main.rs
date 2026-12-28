//! Loops with a `?` and other exits, where single statements stay in Rust.
use std::io::{BufRead, Cursor, Write};

struct Worker {
    input: Cursor<Vec<u8>>,
    sink: Cursor<Vec<u8>>,
    matched: usize,
}

impl Worker {
    fn new(text: &str) -> Worker {
        Worker {
            input: Cursor::new(text.as_bytes().to_vec()),
            sink: Cursor::new(vec![]),
            matched: 0,
        }
    }

    fn count(&mut self) -> std::io::Result<usize> {
        let mut seen = 0;
        loop {
            let mut line = String::new();
            let read = self.input.read_line(&mut line)?;
            if read == 0 {
                break;
            }
            seen += 1;
        }
        Ok(seen)
    }

    fn list(&mut self, what: &str) -> std::io::Result<usize> {
        let mut seen = 0;
        for line in ["x", "needle"] {
            seen += 1;
            if line.contains(what) {
                self.matched += 1;
                write!(self.sink, "{seen}:{line}")?;
            }
        }
        Ok(seen)
    }

    fn search(&mut self, what: &str) -> std::io::Result<usize> {
        let mut seen = 0;
        loop {
            let mut line = String::new();
            let read = self.input.read_line(&mut line)?;
            if read == 0 {
                break;
            }
            seen += 1;
            if line.contains(what) {
                self.matched += 1;
                self.sink.write_all(line.as_bytes())?;
            }
        }
        Ok(seen)
    }

    /// Skips lines with `continue`, and leaves with a value.
    fn first(&mut self, what: &str) -> std::io::Result<Option<String>> {
        loop {
            let mut line = String::new();
            if self.input.read_line(&mut line)? == 0 {
                return Ok(None);
            }
            if line.starts_with('#') {
                continue;
            }
            if line.contains(what) {
                return Ok(Some(line.trim().to_string()));
            }
            self.matched += 10;
        }
    }

    /// The outer loop is left from within the inner one.
    fn nested(&mut self, stop: &str) -> std::io::Result<Vec<usize>> {
        let mut words = vec![];
        'lines: loop {
            let mut line = String::new();
            let read = self.input.read_line(&mut line)?;
            if read == 0 {
                break;
            }
            let mut n = 0;
            for word in line.split_whitespace() {
                if word == stop {
                    break 'lines;
                }
                if word == "-" {
                    continue 'lines;
                }
                n += 1;
            }
            words.push(n);
        }
        Ok(words)
    }

    /// Returns early from several branches, some by way of a `?`.
    fn scan(&mut self, limit: usize, stop_on_miss: bool) -> std::io::Result<bool> {
        loop {
            let mut line = String::new();
            if self.input.read_line(&mut line)? == 0 {
                break;
            }
            let exhausted = self.matched >= limit;
            if exhausted && !stop_on_miss {
                return Ok(false);
            }
            let hit = !exhausted && self.check(&line)?;
            if hit {
                self.matched += 1;
                if !self.check(&line)? {
                    return Ok(false);
                }
                if !self.emit(&line)? {
                    return Ok(false);
                }
            } else if line.len() > 3 {
                if !self.emit(&line)? {
                    return Ok(false);
                }
            }
            if stop_on_miss && !hit && self.matched > 0 {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn check(&self, line: &str) -> std::io::Result<bool> {
        if line.contains('!') {
            return Err(std::io::Error::other("bang"));
        }
        Ok(line.contains("needle"))
    }

    fn emit(&self, line: &str) -> std::io::Result<bool> {
        Ok(!line.contains("stop"))
    }
}

fn main() {
    let text = "# needle\na\nneedle one\n- b\nc d stop\ne\n";
    println!("{}", Worker::new(text).count().unwrap());
    let mut w = Worker::new(text);
    println!("{} {}", w.list("needle").unwrap(), w.matched);
    println!("{} {}", w.search("needle").unwrap(), w.matched);
    let mut w = Worker::new(text);
    println!("{:?} {}", w.first("needle").unwrap(), w.matched);
    println!("{:?} {}", w.first("zebra").unwrap(), w.matched);
    println!("{:?}", Worker::new(text).nested("stop").unwrap());
    println!("{:?}", Worker::new(text).nested("zebra").unwrap());
    for (text, limit, stop) in [
        ("needle\nlong line\nx\n", 5, false),
        ("needle\nneedle stop\n", 5, false),
        ("needle\nfail!\n", 5, false),
        ("needle\nneedle\n", 1, false),
        ("needle\nx\nneedle\n", 5, true),
        ("long line stop\n", 5, false),
    ] {
        let mut w = Worker::new(text);
        let found = w.scan(limit, stop).map_err(|e| e.to_string());
        println!("{found:?} {}", w.matched);
    }
    // Bytes that are not UTF-8 fail the first `?`.
    let mut w = Worker::new("a\n");
    w.input = Cursor::new(vec![b'a', b'\n', 0xff, b'\n']);
    println!("{:?}", w.count().map_err(|e| e.kind().to_string()));
}
