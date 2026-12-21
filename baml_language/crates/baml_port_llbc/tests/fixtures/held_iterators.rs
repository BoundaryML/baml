//! Iterators a struct holds, and that are cloned, peeked at or drained.
use std::iter::Peekable;
use std::str::Chars;

struct Parser<'a> {
    chars: Peekable<Chars<'a>>,
    cur: Option<char>,
    groups: Vec<Vec<char>>,
    starts: Vec<usize>,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Parser<'a> {
        Parser {
            chars: text.chars().peekable(),
            cur: None,
            groups: vec![vec![]],
            starts: vec![],
        }
    }

    fn bump(&mut self) -> Option<char> {
        self.cur = self.chars.next();
        self.cur
    }

    fn peek(&mut self) -> Option<char> {
        self.chars.peek().copied()
    }

    /// Consumes `:name:`, or nothing.
    fn class(&mut self) -> Option<String> {
        let chars = self.chars.clone();
        let cur = self.cur;
        let mut name = String::new();
        if self.bump() == Some(':') {
            while let Some(c) = self.bump() {
                if c == ':' {
                    return Some(name);
                }
                name.push(c);
            }
        }
        self.chars = chars;
        self.cur = cur;
        None
    }

    fn close(&mut self) -> Vec<Vec<char>> {
        let start = self.starts.pop().unwrap_or(0);
        self.groups.drain(start..).collect()
    }
}

struct Tokens<'a> {
    rest: std::slice::Iter<'a, i32>,
    taken: i32,
}

impl<'a> Tokens<'a> {
    fn new(of: &'a [i32]) -> Tokens<'a> {
        Tokens {
            rest: of.iter(),
            taken: 0,
        }
    }

    fn take(&mut self) -> Option<i32> {
        let x = self.rest.next()?;
        self.taken += 1;
        Some(*x)
    }
}

fn first(mut xs: std::slice::Iter<'_, i32>) -> Option<i32> {
    xs.next().copied()
}

#[test]
fn a_cloned_iterator_is_advanced_alone() {
    let mut p = Parser::new(":ab:c:d");
    assert_eq!(p.class(), Some("ab".to_string()));
    assert_eq!(p.peek(), Some('c'));
    assert_eq!(p.class(), None);
    assert_eq!(p.bump(), Some('c'));
    assert_eq!(p.class(), None);
    assert_eq!(p.bump(), Some(':'));
    assert_eq!(p.bump(), Some('d'));
    assert_eq!(p.peek(), None);
    assert_eq!(p.bump(), None);
}

#[test]
fn an_iterator_in_a_struct_leaves_its_list_alone() {
    let xs = vec![1, 2, 3];
    let mut t = Tokens::new(&xs);
    assert_eq!(t.take(), Some(1));
    assert_eq!(t.take(), Some(2));
    assert_eq!(t.taken, 2);
    assert_eq!(xs.len(), 3);
    assert_eq!(first(xs.iter()), Some(1));
    assert_eq!(xs, [1, 2, 3]);
}

#[test]
fn peeks_without_advancing() {
    let mut it = "a1b22".chars().peekable();
    let mut out = vec![];
    while let Some(c) = it.next() {
        let mut word = c.to_string();
        while let Some(d) = it.peek() {
            if !d.is_ascii_digit() {
                break;
            }
            word.push(*d);
            it.next();
        }
        out.push(word);
    }
    assert_eq!(out, ["a1", "b22"]);
}

#[test]
fn drains_a_range() {
    let mut p = Parser::new("");
    p.groups = vec![vec!['a'], vec!['b'], vec!['c']];
    p.starts.push(1);
    assert_eq!(p.close(), [vec!['b'], vec!['c']]);
    assert_eq!(p.groups, [vec!['a']]);
    let mut xs = vec![1, 2, 3, 4, 5];
    let cut: Vec<i32> = xs.drain(1..3).collect();
    assert_eq!((cut, xs.as_slice()), (vec![2, 3], &[1, 4, 5][..]));
    xs.drain(..1);
    assert_eq!(xs, [4, 5]);
    xs.drain(..);
    assert!(xs.is_empty());
}

#[test]
#[should_panic]
fn draining_past_the_end_panics() {
    let mut xs = vec![1, 2];
    xs.drain(1..3);
}

struct Shelf {
    items: Vec<i32>,
}

impl Shelf {
    fn iter(&self) -> std::slice::Iter<'_, i32> {
        self.items.iter()
    }
}

#[test]
fn an_iterator_a_function_gives_leaves_the_list_alone() {
    let shelf = Shelf {
        items: vec![4, 5, 6],
    };
    let mut it = shelf.iter();
    assert_eq!(it.next(), Some(&4));
    let mut again = it.clone();
    assert_eq!(again.next(), Some(&5));
    assert_eq!(it.next(), Some(&5));
    let mut t = Tokens {
        rest: shelf.iter(),
        taken: 0,
    };
    assert_eq!(t.take(), Some(4));
    assert_eq!(shelf.items, [4, 5, 6]);
}

/// Named as a `for` loop names its own.
fn first_kept(label: &[u8]) -> Option<u8> {
    let mut seen;
    let mut iter = label.iter();
    loop {
        match iter.next() {
            None => {
                return None;
            }
            Some(byte) => match *byte {
                1u8 | 2u8 => {
                    continue;
                }
                b'A'..=b'Z' => {
                    seen = *byte + 1;
                    break;
                }
                _ => {
                    return None;
                }
            },
        }
    }
    loop {
        match iter.next() {
            None => {
                break;
            }
            Some(byte) => match *byte {
                1u8 => {
                    continue;
                }
                _ => {
                    seen += *byte;
                }
            },
        }
    }
    Some(seen)
}

#[test]
fn an_iterator_named_iter_is_advanced_apart_from_its_list() {
    let label = [1, 2, 65, 1, 3];
    assert_eq!(first_kept(&label), Some(69));
    assert_eq!(first_kept(&label[..2]), None);
    assert_eq!(first_kept(&[7]), None);
    assert_eq!(label.len(), 5);
}
