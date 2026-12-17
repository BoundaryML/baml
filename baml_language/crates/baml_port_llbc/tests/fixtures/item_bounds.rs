//! Iterators whose items are bounded by a trait, text written to a type of
//! the crate, traits implemented for `&mut T`, and the std functions that
//! code like this calls.

use std::fmt::{self, Write as _};
use std::num::FpCategory;

trait Show {
    fn show(&self) -> String;
}

impl Show for String {
    fn show(&self) -> String {
        format!("<{self}>")
    }
}

impl Show for i64 {
    fn show(&self) -> String {
        format!("#{self}")
    }
}

impl<T: Show + ?Sized> Show for &T {
    fn show(&self) -> String {
        (**self).show()
    }
}

enum Mark {
    Dot,
    Text(String),
}

impl Show for Mark {
    fn show(&self) -> String {
        match self {
            Mark::Dot => ".".to_string(),
            Mark::Text(t) => t.clone(),
        }
    }
}

fn show_all<I>(items: I) -> String
where
    I: IntoIterator,
    I::Item: Show,
{
    let mut out = String::new();
    for item in items {
        out.push_str(&item.show());
    }
    out
}

/// What takes the items, as a `Serializer` takes values.
trait Sink: Sized {
    type Error;
    fn put<T: Show>(&mut self, item: &T) -> Result<(), Self::Error>;

    fn put_all<I>(mut self, items: I) -> Result<Self, Self::Error>
    where
        I: IntoIterator,
        <I as IntoIterator>::Item: Show,
    {
        let mut iter = items.into_iter();
        iter.try_for_each(|item| self.put(&item))?;
        Ok(self)
    }
}

struct Limited {
    out: Vec<String>,
    left: usize,
}

impl Sink for &mut Limited {
    type Error = String;

    fn put<T: Show>(&mut self, item: &T) -> Result<(), String> {
        if self.left == 0 {
            return Err(format!("no room for {}", item.show()));
        }
        self.left -= 1;
        self.out.push(item.show());
        Ok(())
    }
}

/// A union that its methods change in place, one through another.
enum State {
    Running { steps: usize, log: Vec<String> },
    #[allow(dead_code)]
    Idle,
}

trait Step {
    fn step(&mut self, by: usize) -> usize;
}

trait Jump {
    fn jump(&mut self) -> usize;
}

impl Step for State {
    fn step(&mut self, by: usize) -> usize {
        match self {
            State::Running { steps, log } => {
                *steps += by;
                log.push(format!("{by}"));
                *steps
            }
            State::Idle => 0,
        }
    }
}

impl Jump for State {
    fn jump(&mut self) -> usize {
        Step::step(self, 10)
    }
}

fn jump_twice<J: Jump>(mut on: J) -> (usize, J) {
    on.jump();
    (on.jump(), on)
}

/// Escapes what is written to it.
struct Escaped<'a> {
    out: &'a mut Vec<u8>,
    fail_on: Option<char>,
}

impl fmt::Write for Escaped<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        if self.fail_on.is_some_and(|c| s.contains(c)) {
            return Err(fmt::Error);
        }
        for b in s.bytes() {
            if b == b'"' {
                self.out.push(b'\\');
            }
            self.out.push(b);
        }
        Ok(())
    }
}

fn escape<T: fmt::Display + ?Sized>(value: &T, fail_on: Option<char>) -> Option<String> {
    let mut out = vec![];
    let mut to = Escaped {
        out: &mut out,
        fail_on,
    };
    match write!(to, "[{value}]") {
        Ok(()) => {}
        Err(fmt::Error) => return None,
    }
    to.write_char('"').ok()?;
    String::from_utf8(out).ok()
}

fn category(x: f64) -> &'static str {
    match x.classify() {
        FpCategory::Nan | FpCategory::Infinite => "null",
        FpCategory::Zero => "zero",
        _ => "number",
    }
}

const U: u8 = b'u';

/// What a byte is escaped with, or 0.
static ESCAPES: [u8; 36] = [
    U, U, U, U, U, U, U, U, b'b', b't', b'n', U, U, b'r', U, U, U, U, U, U, U, U, U, U, U, U, U, U,
    U, U, U, U, 0, 0, b'"', 0,
];

fn escaped(byte: u8) -> char {
    let found = match ESCAPES[byte as usize] {
        0 => Mark::Text("as it is".to_string()),
        U => Mark::Dot,
        b'n' => Mark::Text("new line".to_string()),
        b'"' | b't' | b'b' | b'r' => return '2',
        _ => unsafe { std::hint::unreachable_unchecked() },
    };
    found.show().chars().next().unwrap_or(' ')
}

fn sum(mut rest: &[u32]) -> u32 {
    let mut total = 0;
    while let Some((first, others)) = rest.split_first() {
        total = total * 10 + first;
        rest = others;
    }
    total
}

#[test]
fn items_with_a_bound() {
    let names = vec!["a".to_string(), "b".to_string()];
    assert_eq!(show_all(&names), "<a><b>");
    assert_eq!(show_all(names.iter().filter(|n| *n != "a")), "<b>");
    assert_eq!(show_all(vec![1i64, 2]), "#1#2");
    assert_eq!(show_all(names), "<a><b>");
}

#[test]
fn items_that_need_stand_ins() {
    let marks = vec![Mark::Dot, Mark::Text("x".to_string())];
    assert_eq!(show_all(&marks), ".x");
    assert_eq!(show_all(marks), ".x");
}

#[test]
fn a_trait_for_a_mutable_reference() {
    let mut to = Limited {
        out: vec![],
        left: 3,
    };
    assert!((&mut to).put_all(vec![1i64, 2]).is_ok());
    let names = vec!["a".to_string(), "b".to_string()];
    let failed = (&mut to).put_all(&names);
    assert_eq!(failed.err(), Some("no room for <b>".to_string()));
    assert_eq!(to.out, vec!["#1", "#2", "<a>"]);
    assert_eq!(to.left, 0);
}

#[test]
fn a_union_changed_through_another_method() {
    let mut on = State::Running {
        steps: 1,
        log: vec![],
    };
    assert_eq!(on.jump(), 11);
    let (at, on) = jump_twice(on);
    assert_eq!(at, 31);
    let State::Running { steps, log } = on else {
        panic!("it was running");
    };
    assert_eq!((steps, log.join(",")), (31, "10,10,10".to_string()));
}

#[test]
fn text_written_to_a_local_type() {
    assert_eq!(escape("a\"b", None).as_deref(), Some("[a\\\"b]\\\""));
    assert_eq!(escape("a!", Some('!')), None);
}

#[test]
fn float_categories() {
    let of = [f64::NAN, f64::INFINITY, -0.0, 1.5, 5e-324].map(category);
    assert_eq!(of, ["null", "null", "zero", "number", "number"]);
    assert_eq!(5e-324f64.classify(), FpCategory::Subnormal);
    assert_eq!(1e-40f32.classify(), FpCategory::Subnormal);
    assert_eq!(1e-40f64.classify(), FpCategory::Normal);
}

#[test]
fn a_table() {
    let found: String = [0, 10, 32, 34].into_iter().map(escaped).collect();
    assert_eq!(found, ".na2");
}

#[test]
fn split_slices() {
    assert_eq!(sum(&[1, 2, 3]), 123);
    assert_eq!([1, 2, 3].split_last(), Some((&3, &[1, 2][..])));
    assert_eq!("abc".to_string().into_boxed_str().len(), 3);
}
