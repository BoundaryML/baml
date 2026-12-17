use std::cell::RefCell;
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq)]
enum Part {
    Text(Vec<u8>),
    Line,
}

#[derive(Debug, Default)]
struct Inner {
    count: u32,
    label: String,
}

#[derive(Debug, Default)]
struct Config(Rc<Inner>);

struct Writer {
    buf: Vec<u8>,
}

impl Writer {
    fn get_mut(&mut self) -> &mut Vec<u8> {
        &mut self.buf
    }
}

struct Printer {
    wtr: RefCell<Writer>,
    count: RefCell<u32>,
}

impl Printer {
    fn writer(&mut self) -> &mut Writer {
        self.wtr.get_mut()
    }
}

fn replace(bytes: &[u8], sep: u8) -> Vec<u8> {
    let mut bytes = bytes.to_vec();
    for b in bytes.iter_mut() {
        if *b == b'/' {
            *b = sep;
        }
    }
    for b in &mut bytes {
        *b += 1;
    }
    bytes
}

fn digits(mut n: u64) -> Vec<u8> {
    let mut buf = [0; 4];
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    buf[i..].to_vec()
}

fn classify(text: &str) -> Result<u32, String> {
    #[derive(Debug)]
    enum State {
        Start,
        Open,
    }

    let mut state = State::Start;
    let mut name = String::new();
    let mut opened = 0;
    for ch in text.chars() {
        state = match state {
            State::Start => {
                if ch == '{' {
                    opened += 1;
                    name.clear();
                    State::Open
                } else {
                    State::Start
                }
            }
            State::Open => {
                if ch == '}' {
                    State::Start
                } else if ch == '{' {
                    return Err(format!("nested at {}", name));
                } else {
                    name.push(ch);
                    State::Open
                }
            }
        };
    }
    Ok(opened)
}

pub fn mutation(seed: u8) -> Vec<u32> {
    let parts = vec![Part::Text(vec![seed]), Part::Line];
    let config = Config::default();
    let mut printer = Printer {
        wtr: RefCell::new(Writer { buf: vec![] }),
        count: RefCell::new(0),
    };
    printer.writer().get_mut().push(seed);
    printer.wtr.borrow_mut().buf.extend_from_slice(b"xy");
    let mut local = vec![seed];
    local.extend_from_slice(&[seed, seed][1..]);
    let owned = printer.wtr.borrow().buf.to_owned();
    let replaced = replace(b"a/b", b'-');
    let count = printer.count.get_mut().clone();
    let mut controls = 0;
    for ch in "a\tb\u{7f}\u{85}\u{a0}".chars() {
        if ch.is_control() {
            controls += 1;
        }
    }
    vec![
        parts.contains(&Part::Line) as u32,
        parts.contains(&Part::Text(vec![seed + 1])) as u32,
        config.0.count + config.0.label.len() as u32,
        owned.len() as u32 + local.len() as u32 * 10,
        count,
        replaced[1] as u32,
        replaced[2] as u32,
        digits(907).len() as u32,
        digits(907)[0] as u32,
        classify("{ab}{c}").unwrap(),
        classify("{a{").unwrap_err().len() as u32,
        controls,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutates_places() {
        assert_eq!(mutation(7), vec![1, 0, 0, 23, 0, 46, 99, 3, 57, 2, 11, 3]);
    }
}
