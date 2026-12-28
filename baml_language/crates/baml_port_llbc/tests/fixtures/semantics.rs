//! Integer widths, byte offsets, sorted maps and panicking tests.

use std::collections::{BTreeMap, BTreeSet};

fn add8(a: u8, b: u8) -> u8 {
    a + b
}
fn sub(a: usize, b: usize) -> usize {
    a - b
}
#[test]
#[should_panic]
fn add_overflows() {
    add8(200, 100);
}
#[test]
#[should_panic]
fn sub_overflows() {
    sub(1, 2);
}
#[test]
fn bytes_index_strings() {
    let s = "h\u{e9}llo";
    assert_eq!(s.len(), 6);
    assert_eq!(&s[3..5], "ll");
    assert_eq!(&s[..1], "h");
    assert_eq!(s.as_bytes()[1], 0xc3);
}
#[test]
fn btree_is_sorted() {
    let mut m = BTreeMap::new();
    m.insert(3, "c");
    m.insert(1, "a");
    m.insert(2, "b");
    let keys: Vec<i32> = m.keys().copied().collect();
    assert_eq!(keys, vec![1, 2, 3]);
    let mut s = BTreeSet::new();
    s.insert("z");
    s.insert("a");
    let v: Vec<&str> = s.iter().copied().collect();
    assert_eq!(v, vec!["a", "z"]);
}
#[test]
fn division() {
    assert_eq!(-7 / 2, -3);
    assert_eq!(-7 % 2, -1);
    assert_eq!(1u32.wrapping_sub(2), u32::MAX);
    assert_eq!(0x80u8 << 1, 0);
    assert_eq!(!0u8, 255);
    assert_eq!(!5i32, -6);
    assert_eq!(1u8.checked_sub(2), None);
}
#[test]
fn chars() {
    let up: String = "a\u{e9}b".chars().rev().collect();
    assert_eq!(up, "b\u{e9}a");
    assert!('a' < 'b');
    assert_eq!('a' as u32 + 1, 98);
    assert_eq!(" x ".trim(), "x");
}
#[test]
fn shadowed_loops() {
    let mut out = vec![];
    'a: for i in 0..5 {
        for j in 0..5 {
            if j == 3 {
                continue 'a;
            }
            if i == 2 {
                break 'a;
            }
            out.push(i * 10 + j);
        }
    }
    assert_eq!(out, vec![0, 1, 2, 10, 11, 12]);
}

#[test]
fn a_range_keeps_the_bounds_it_was_made_with() {
    let v = vec![1, 2, 3, 4];
    let mut n = 2;
    let r = 0..n;
    let mut sums = vec![];
    for _ in 0..2 {
        sums.push(v[r.clone()].len());
        n += 1;
    }
    assert_eq!(sums, vec![2, 2]);
    assert_eq!(n, 4);
    let mut w = 1..3;
    w.start = 0;
    assert_eq!(v[w].len(), 3);
}

struct Lit {
    b: Vec<u8>,
}
struct Seq {
    lits: Option<Vec<Lit>>,
}
impl Seq {
    fn total(&self) -> Option<usize> {
        let mut n = 0;
        for l in self.lits.as_ref()?.iter().map(|x| x.b.len()) {
            n += l;
        }
        Some(n)
    }
    fn push(&mut self) {
        if let Some(ref mut v) = self.lits {
            v.push(Lit { b: vec![1] });
        }
    }
}
#[test]
fn loops_over_options_and_borrowed_lists() {
    let mut s = Seq { lits: Some(vec![]) };
    s.push();
    s.push();
    assert_eq!(s.total(), Some(2));
    let xs = [None, Some(1), None, Some(3)];
    let mut seen = 0;
    for x in xs {
        if let Some(n) = x {
            seen += n;
        } else {
            seen += 10;
        }
    }
    assert_eq!(seen, 24);
}
