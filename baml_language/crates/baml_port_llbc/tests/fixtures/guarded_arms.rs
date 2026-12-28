//! A guarded arm copies the arms after it, with the locals they set.
struct Error {
    pair: (char, char),
}
fn add_to_last(glob: &str, r: &mut (char, char), add: char) -> Result<(), Error> {
    r.1 = add;
    if r.1 < r.0 {
        Err(Error { pair: (r.0, r.1) })
    } else {
        Ok(())
    }
}
struct Glob {
    toks: Vec<Vec<char>>,
    chars: Vec<char>,
    at: usize,
    loose: bool,
}
impl Glob {
    fn bump(&mut self) -> Option<char> {
        let c = self.chars.get(self.at).copied();
        self.at += 1;
        c
    }
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }
    fn named(&mut self) -> Option<&'static [(char, char)]> {
        self.bump();
        if self.bump() == Some('d') {
            Some(&[('0', '9')])
        } else {
            None
        }
    }
    fn push(&mut self, c: char) -> Result<(), Error> {
        if let Some(ref mut t) = self.toks.last_mut() {
            return Ok(t.push(c));
        }
        Err(Error { pair: (c, c) })
    }
    fn class(&mut self) -> Result<(), Error> {
        let saved = self.at;
        let mut ranges = vec![];
        let mut first = true;
        let mut in_range = false;
        loop {
            let Some(c) = self.bump() else {
                return if self.loose == true {
                    self.at = saved;
                    self.push('[')
                } else {
                    Err(Error { pair: ('[', '[') })
                };
            };
            match c {
                ']' => {
                    if first {
                        ranges.push((']', ']'));
                    } else {
                        break;
                    }
                }
                '-' => {
                    if first {
                        ranges.push(('-', '-'));
                    } else if in_range {
                        let r = ranges.last_mut().unwrap();
                        add_to_last("", r, '-')?;
                        in_range = false;
                    } else {
                        in_range = true;
                    }
                }
                '[' if !in_range && self.peek() == Some(':') => {
                    if let Some(more) = self.named() {
                        ranges.extend(more);
                        in_range = false;
                    } else {
                        ranges.push(('[', '['));
                        in_range = false;
                    }
                }
                c => {
                    if in_range {
                        add_to_last("", ranges.last_mut().unwrap(), c)?;
                    } else {
                        ranges.push((c, c));
                    }
                    in_range = false;
                }
            }
            first = false;
        }
        for (a, b) in ranges {
            self.push(a)?;
            self.push(b)?;
        }
        self.push('.')
    }
}
fn glob(text: &str, loose: bool) -> Result<String, (char, char)> {
    let mut g = Glob {
        toks: vec![vec![]],
        chars: text.chars().collect(),
        at: 0,
        loose,
    };
    g.class().map_err(|e| e.pair)?;
    Ok(g.toks[0].iter().collect())
}
#[test]
fn globs() {
    assert!(glob("a-cx]", false) == Ok("acxx.".to_string()));
    assert!(glob("c-a]", false) == Err(('c', 'a')));
    assert!(glob("c-", false) == Err(('[', '[')));
    assert!(glob("c-", true) == Ok("[".to_string()));
    assert!(glob("a[:d-", true) == Ok("[".to_string()));
    assert!(glob("a[:d]", true) == Ok("aa09.".to_string()));
    assert!(glob("a-[:d]", true) == Err(('a', '[')));
    assert!(glob("a--]", false) == Err(('a', '-')));
}

fn checked(n: u32) -> Result<u32, String> {
    let found: Result<u32, String> = Ok(n);
    match found {
        Ok(n) => Ok(n + 1),
        Err(why) => Err(format!("failed: {why}")),
    }
}

#[test]
fn arms_for_what_a_value_is_not() {
    assert_eq!(checked(4), Ok(5));
}
