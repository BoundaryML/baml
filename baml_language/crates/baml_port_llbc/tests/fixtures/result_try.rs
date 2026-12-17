use std::process::ExitCode;

type Outcome<T> = Result<T, usize>;

fn search(n: usize) -> Outcome<bool> {
    if n > 1 { Err(n) } else { Ok(n == 1) }
}

fn run(n: usize) -> Outcome<ExitCode> {
    let found = search(n)?;
    Ok(if found {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn score(n: usize) -> usize {
    match run(n) {
        Ok(_) => 0,
        Err(error) => error + 10,
    }
}

#[test]
fn propagates_error() {
    assert_eq!(score(1), 0);
    assert_eq!(score(0), 0);
    assert_eq!(score(7), 17);
}

struct Failure {
    code: usize,
}

impl From<usize> for Failure {
    fn from(code: usize) -> Self {
        Failure { code: code * 2 }
    }
}

fn converted(n: usize) -> Result<bool, Failure> {
    let found = search(n)?;
    Ok(found)
}

fn converted_code(n: usize) -> usize {
    match converted(n) {
        Ok(found) => usize::from(found),
        Err(e) => e.code,
    }
}

#[test]
fn converts_the_error() {
    assert_eq!(converted_code(1), 1);
    assert_eq!(converted_code(7), 14);
}

fn odd(n: i32) -> Result<(), String> {
    if n % 2 == 0 {
        return Err(format!("{n} is even"));
    }
    Ok(())
}

fn validate(parts: &[i32]) -> Result<(), String> {
    let err = |what: &str| what.to_string();
    if parts.is_empty() {
        return Ok(());
    }
    if parts.iter().all(|p| *p > 10) {
        return Err(err("all big"));
    }
    if parts.contains(&0) {
        if parts.contains(&1) && !parts.contains(&2) {
            return Err(err("no two"));
        }
        odd(parts[0])?;
    } else {
        return Err(err("no zero"));
    }
    Ok(())
}

#[test]
fn branches_without_values() {
    assert_eq!(validate(&[]), Ok(()));
    assert_eq!(validate(&[11, 12]), Err("all big".to_string()));
    assert_eq!(validate(&[0, 1]), Err("no two".to_string()));
    assert_eq!(validate(&[4, 0]), Err("4 is even".to_string()));
    assert_eq!(validate(&[3, 0]), Ok(()));
    assert_eq!(validate(&[3]), Err("no zero".to_string()));
}

#[derive(Debug, PartialEq)]
pub enum Found {
    Continue,
    Stop,
}

pub struct Lines {
    at: usize,
    after: usize,
    fail_at: usize,
}

impl Lines {
    fn find(&mut self, buf: &[u8]) -> Result<Option<usize>, String> {
        Ok(buf[self.at..].iter().position(|b| *b == b'\n').map(|i| self.at + i + 1))
    }

    fn context(&mut self, end: usize) -> Result<bool, String> {
        if end == self.fail_at {
            return Err(format!("at {end}"));
        }
        self.after += 1;
        Ok(end != 3)
    }

    /// The loop ends in two ways, so the code after it is written out twice.
    fn run(&mut self, buf: &[u8]) -> Result<Found, String> {
        while !buf[self.at..].is_empty() {
            if let Some(end) = self.find(buf)? {
                if !self.context(end)? {
                    return Ok(Found::Stop);
                }
                self.at = end;
            } else {
                break;
            }
        }
        if !self.context(buf.len())? {
            return Ok(Found::Stop);
        }
        if self.at == 0 && self.after == 1 {
            return Ok(Found::Stop);
        }
        self.at = buf.len();
        Ok(Found::Continue)
    }
}

#[test]
fn a_question_mark_in_shared_code() {
    let run = |buf: &[u8], fail_at| {
        let mut l = Lines { at: 0, after: 0, fail_at };
        let found = l.run(buf);
        (found, l.at, l.after)
    };
    assert_eq!(run(b"a\nbcd\ne", 99), (Ok(Found::Continue), 7, 3));
    assert_eq!(run(b"a\nbcd\n", 6), (Err("at 6".to_string()), 2, 1));
    assert_eq!(run(b"a\nbcd", 5), (Err("at 5".to_string()), 2, 1));
    assert_eq!(run(b"ab\nc", 99), (Ok(Found::Stop), 0, 1));
    assert_eq!(run(b"abcd", 99), (Ok(Found::Stop), 0, 1));
}

#[derive(Debug, PartialEq)]
pub enum Why {
    Empty(String),
    Bad(u32),
}

fn number(s: &str) -> Result<u32, Why> {
    if s.is_empty() {
        return Err(Why::Empty("number".into()));
    }
    s.parse::<u32>().map_err(|_| Why::Bad(s.len() as u32))
}

/// What is kept until after other work is only ever an error where the paths
/// meet.
fn second(lines: &[&str], seen: &mut Vec<String>) -> Result<u32, Option<Why>> {
    let first = match lines.iter().next() {
        Some(line) => match number(line) {
            Ok(n) => n,
            Err(why) => {
                seen.push(format!("first {line}"));
                return Err(Some(why));
            }
        },
        None => return Err(None),
    };
    let words: Vec<String> = lines[1..].iter().map(|l| l.to_string()).collect();
    let next = match words.into_iter().next() {
        Some(word) if word.len() < 4 => word,
        Some(word) => return Err(Some(Why::Empty(word))),
        None => return Err(None),
    };
    number(&next).map(|n| n + first).map_err(Some)
}

#[test]
fn errors_from_several_paths() {
    let mut seen = vec![];
    assert_eq!(second(&["1", "2"], &mut seen), Ok(3));
    assert_eq!(second(&[], &mut seen), Err(None));
    assert_eq!(second(&["1"], &mut seen), Err(None));
    assert_eq!(second(&["x"], &mut seen), Err(Some(Why::Bad(1))));
    assert_eq!(second(&["1", "long"], &mut seen), Err(Some(Why::Empty("long".into()))));
    assert_eq!(second(&["1", ""], &mut seen), Err(Some(Why::Empty("number".into()))));
    assert_eq!(seen, ["first x"]);
    let kept: Vec<Result<u32, Why>> = [1, 2].into_iter().map(Ok).collect();
    assert_eq!(kept, [Ok(1), Ok(2)]);
}
