//! Values that are equal in Rust are equal in BAML, where `==` also compares
//! the type arguments of lists and generic classes.

use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
enum Size {
    Small,
    Big(u32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Unit {
    A,
    B,
}

#[derive(Clone, Debug, PartialEq)]
struct Named<T> {
    value: T,
}

fn size(n: u32) -> Result<Size, String> {
    match n {
        0 => Ok(Size::Small),
        9 => Err("nine".to_string()),
        n => Ok(Size::Big(n)),
    }
}

fn sizes() -> Vec<Size> {
    vec![Size::Small, Size::Small]
}

fn maybe(n: i32) -> Option<i32> {
    (n > 0).then_some(n)
}

fn same<T: PartialEq>(a: T, b: T) -> bool {
    a == b
}

#[test]
fn results() {
    assert_eq!(size(0), Ok(Size::Small));
    assert_eq!(size(3), Ok(Size::Big(3)));
    assert_eq!(size(9), Err("nine".to_string()));
    assert_ne!(size(3), Ok(Size::Small));
    let hit = if size(0) == Ok(Size::Small) { 1 } else { 2 };
    assert_eq!(hit, 1);
}

#[test]
fn lists() {
    assert_eq!(sizes(), vec![Size::Small, Size::Small]);
    assert!(sizes() == [Size::Small, Size::Small]);
    assert!(sizes() != [Size::Small]);
    assert_eq!(vec![maybe(1)], vec![Some(1)]);
    assert_eq!(vec![maybe(0)], vec![None]);
    assert_eq!(vec![Unit::A], vec![Unit::A]);
    assert_ne!(vec![Unit::A], vec![Unit::B]);
    let all: Vec<Size> = (0..2).map(|_| Size::Small).collect();
    assert_eq!(all, sizes());
    assert_eq!((sizes(), maybe(2)), (vec![Size::Small, Size::Small], Some(2)));
}

#[test]
fn ranges() {
    let squares: Vec<usize> = (1..4).map(|n| n * n).collect();
    assert_eq!(squares, [1, 4, 9]);
    let n = 5;
    let odd: Vec<i32> = (2..n).filter(|n| *n % 2 == 1).collect();
    assert_eq!(odd, [3]);
    let none: Vec<i32> = (n..2).map(|n| n + 1).collect();
    assert!(none.is_empty());
    assert!((0..n).any(|x| x == 4));
}

#[test]
fn maps() {
    let mut a = BTreeMap::new();
    a.insert("a".to_string(), Size::Small);
    let mut b: BTreeMap<String, Size> = BTreeMap::new();
    for name in ["a"] {
        b.insert(name.to_string(), sizes()[0].clone());
    }
    assert_eq!(a, b);
}

#[test]
fn generics() {
    let small = Named { value: sizes()[0].clone() };
    assert_eq!(small, Named { value: Size::Small });
    assert_eq!(Named { value: maybe(1) }, Named { value: Some(1) });
    assert!(same(size(0), Ok(Size::Small)));
    assert!(same(Some(Size::Small), Some(sizes()[1].clone())));
}

/// A value with an impl for each type it compares with: the one for `str`
/// and the one for `&str` are two functions, and a comparison uses the one
/// Rust does.
#[derive(Debug)]
struct Label(String);

impl PartialEq<str> for Label {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

impl PartialEq<&str> for Label {
    fn eq(&self, other: &&str) -> bool {
        self.0.eq_ignore_ascii_case(other)
    }
}

impl PartialEq<String> for Label {
    fn eq(&self, other: &String) -> bool {
        self.0.len() == other.len()
    }
}

fn labels() -> Vec<Label> {
    vec![Label("One".to_owned()), Label("Two".to_owned())]
}

#[test]
fn impls_by_the_other_type() {
    assert_eq!(labels(), ["one", "TWO"]);
    assert!(labels() != ["one", "three"]);
    assert_eq!(labels(), ["abc".to_owned(), "xyz".to_owned()]);
    assert!(Label("a".to_owned()) == "A");
    assert!(Label("a".to_owned()) != "b");
}
