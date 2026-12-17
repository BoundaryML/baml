//! Iterators consumed in one call, text predicates, and non-zero integers.

use std::num::{NonZeroU8, NonZeroU64, NonZeroUsize};

/// Panics only if what makes its argument does.
fn used<T>(_: T) {}

fn third(words: &[&str]) -> Option<String> {
    words.iter().nth(2).map(|w| w.to_string())
}

#[test]
fn nth() {
    assert_eq!(third(&["a", "b", "c"]), Some("c".to_string()));
    assert_eq!(third(&["a", "b"]), None);
    assert_eq!("h\u{e9}llo".chars().nth(1), Some('\u{e9}'));
    assert_eq!("".chars().nth(0), None);
    let xs = [1i32, 2, 3];
    assert_eq!(xs.iter().nth(usize::MAX), None);
    assert_eq!(xs.iter().rev().nth(0), Some(&3));
    assert_eq!("a,b,c".split(',').nth(1), Some("b"));
    assert_eq!("a\nb".lines().nth(1), Some("b"));
}

#[test]
fn sums() {
    let xs = vec![1i32, -2, 30];
    assert_eq!(xs.iter().sum::<i32>(), 29);
    assert_eq!(xs.iter().map(|x| x * 2).sum::<i32>(), 58);
    assert_eq!(Vec::<u8>::new().iter().sum::<u8>(), 0);
    assert_eq!(vec![250u8, 5].into_iter().sum::<u8>(), 255);
    assert_eq!([usize::MAX - 1, 1].iter().sum::<usize>(), usize::MAX);
    assert_eq!((1..=4usize).sum::<usize>(), 10);
    assert_eq!([i64::MAX, -1].iter().copied().sum::<i64>(), i64::MAX - 1);
    assert_eq!([0.5f64, 0.25].iter().sum::<f64>(), 0.75);
    assert!(1.0 / Vec::<f64>::new().iter().sum::<f64>() < 0.0);
    assert_eq!(xs.iter().filter(|x| **x > 0).sum::<i32>(), 31);
}

#[test]
#[should_panic]
fn narrow_sum_overflows() {
    let xs = [250u8, 5, 1];
    used(xs.iter().sum::<u8>());
}

#[test]
#[should_panic]
fn wide_sum_overflows() {
    let xs = [u64::MAX, 1];
    used(xs.iter().sum::<u64>());
}

#[test]
#[should_panic]
fn signed_sum_overflows_midway() {
    let xs = [i64::MAX, 1, -1];
    used(xs.iter().sum::<i64>());
}

#[test]
fn counts() {
    let xs = [1i32, 2, 3, 4, 5];
    assert_eq!(xs.iter().filter(|x| **x % 2 == 1).count(), 3);
    assert_eq!(xs.iter().map(|x| x + 1).count(), 5);
    assert_eq!(xs.iter().skip(2).count(), 3);
    assert_eq!(xs.iter().skip(9).count(), 0);
    assert_eq!(xs.iter().take(2).count(), 2);
    assert_eq!(xs.iter().enumerate().count(), 5);
    assert_eq!(xs.iter().zip("ab".chars()).count(), 2);
    assert_eq!(xs.iter().rev().count(), 5);
    assert_eq!("a b c".split(' ').count(), 3);
    assert_eq!("a\nb\n".lines().count(), 2);
    assert_eq!(xs.iter().chain([6, 7].iter()).count(), 7);
    assert_eq!(
        xs.iter()
            .filter_map(|x| if *x > 3 { Some(x * 2) } else { None })
            .count(),
        2
    );
    assert_eq!("banana".chars().filter(|c| *c == 'a').count(), 3);
    assert_eq!((0..7usize).filter(|i| i % 3 == 0).count(), 3);
    assert_eq!("abc".bytes().count(), 3);
    let mut seen = 0;
    let n = xs
        .iter()
        .map(|x| {
            seen += x;
            x
        })
        .count();
    assert_eq!((n, seen), (5, 15));
}

#[test]
fn dedups() {
    let mut v = vec![1, 1, 2, 3, 3, 3, 1];
    v.dedup();
    assert_eq!(v, vec![1, 2, 3, 1]);
    let mut v = vec!["a".to_string(), "A".to_string(), "b".to_string()];
    v.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    assert_eq!(v, vec!["a".to_string(), "b".to_string()]);
    let mut v = vec![10, 11, 20, 12];
    v.dedup_by_key(|x| *x / 10);
    assert_eq!(v, vec![10, 20, 12]);
    // The second argument is the item kept last, not the one just before.
    let mut v = vec![1, 2, 3, 4, 5, 6];
    v.dedup_by(|a, b| *a - *b < 2);
    assert_eq!(v, vec![1, 3, 5]);
    let mut calls = 0;
    let mut empty: Vec<i32> = vec![];
    empty.dedup_by(|_, _| {
        calls += 1;
        true
    });
    assert_eq!(calls, 0);
    let mut one = vec![4];
    one.dedup_by(|_, _| {
        calls += 1;
        true
    });
    assert_eq!((one.len(), calls), (1, 0));
}

struct Tally {
    runs: Vec<i32>,
}

fn squash(t: &mut Tally, also: &mut Vec<i32>) {
    t.runs.dedup();
    also.dedup_by_key(|x| *x % 2);
}

#[test]
fn dedups_through_a_reference() {
    let mut t = Tally {
        runs: vec![7, 7, 8],
    };
    let mut also = vec![1, 3, 2];
    squash(&mut t, &mut also);
    assert_eq!(t.runs, vec![7, 8]);
    assert_eq!(also, vec![1, 2]);
}

#[test]
fn splits_on_white_space() {
    let words: Vec<&str> = "  a\tbc \n\u{a0}d\u{2003}e ".split_whitespace().collect();
    assert_eq!(words, vec!["a", "bc", "d", "e"]);
    assert_eq!("".split_whitespace().count(), 0);
    assert_eq!(" \t ".split_whitespace().next(), None);
    let words: Vec<&str> = " a\u{a0}b c\u{b}d ".split_ascii_whitespace().collect();
    assert_eq!(words, vec!["a\u{a0}b", "c\u{b}d"]);
    let controls: Vec<&str> = "a\u{1c}b\u{85}c\u{b}d\u{feff}e\u{200b}f"
        .split_whitespace()
        .collect();
    assert_eq!(controls, vec!["a\u{1c}b", "c", "d\u{feff}e\u{200b}f"]);
}

fn classes(b: u8) -> String {
    let tests = [
        b.is_ascii(),
        b.is_ascii_alphabetic(),
        b.is_ascii_alphanumeric(),
        b.is_ascii_digit(),
        b.is_ascii_hexdigit(),
        b.is_ascii_lowercase(),
        b.is_ascii_uppercase(),
        b.is_ascii_punctuation(),
        b.is_ascii_graphic(),
        b.is_ascii_whitespace(),
        b.is_ascii_control(),
    ];
    let mut out = String::new();
    for t in tests {
        out.push(if t { '1' } else { '0' });
    }
    out
}

fn char_classes(c: char) -> String {
    let tests = [
        c.is_ascii(),
        c.is_ascii_alphabetic(),
        c.is_ascii_alphanumeric(),
        c.is_ascii_digit(),
        c.is_ascii_hexdigit(),
        c.is_ascii_lowercase(),
        c.is_ascii_uppercase(),
        c.is_ascii_punctuation(),
        c.is_ascii_graphic(),
        c.is_ascii_whitespace(),
        c.is_ascii_control(),
    ];
    let mut out = String::new();
    for t in tests {
        out.push(if t { '1' } else { '0' });
    }
    out
}

#[test]
fn classifies_ascii() {
    let expected = [
        (b'a', "11101100100"),
        (b'z', "11100100100"),
        (b'G', "11100010100"),
        (b'F', "11101010100"),
        (b'0', "10111000100"),
        (b'9', "10111000100"),
        (b'/', "10000001100"),
        (b':', "10000001100"),
        (b'@', "10000001100"),
        (b'[', "10000001100"),
        (b'`', "10000001100"),
        (b'{', "10000001100"),
        (b'~', "10000001100"),
        (b' ', "10000000010"),
        (b'\t', "10000000011"),
        (0x0b, "10000000001"),
        (0x0c, "10000000011"),
        (b'\r', "10000000011"),
        (0x7f, "10000000001"),
        (0, "10000000001"),
        (0x80, "00000000000"),
        (0xff, "00000000000"),
    ];
    for (b, want) in expected {
        assert_eq!(classes(b), want);
        assert_eq!(char_classes(b as char), want);
    }
    assert_eq!(char_classes('\u{661}'), "00000000000");
    assert_eq!(char_classes('\u{fb01}'), "00000000000");
}

#[test]
fn changes_case() {
    assert_eq!(b'q'.to_ascii_uppercase(), b'Q');
    assert_eq!(b'['.to_ascii_lowercase(), b'[');
    assert_eq!(0xe9u8.to_ascii_uppercase(), 0xe9);
    assert_eq!('Q'.to_ascii_lowercase(), 'q');
    assert_eq!('\u{e9}'.to_ascii_uppercase(), '\u{e9}');
    assert!(b'q'.eq_ignore_ascii_case(&b'Q'));
    assert!("aB\u{e9}".eq_ignore_ascii_case("Ab\u{e9}"));
    assert!(!"\u{e9}".eq_ignore_ascii_case("\u{c9}"));
}

fn per_page(n: usize) -> Option<usize> {
    let n = NonZeroUsize::new(n)?;
    Some(100 / n.get())
}

#[test]
fn non_zero() {
    assert_eq!(per_page(7), Some(14));
    assert_eq!(per_page(0), None);
    assert!(NonZeroU8::new(0).is_none());
    assert_eq!(NonZeroU64::new(u64::MAX).unwrap().get(), u64::MAX);
    assert_eq!(NonZeroU8::new(3).map(|n| n.get()).unwrap_or(1), 3);
}

#[test]
fn takes_and_skips_while() {
    let text = "123abc4";
    let digits = text.as_bytes().iter().take_while(|&b| b.is_ascii_digit()).count();
    assert_eq!(digits, 3);
    let rest: Vec<u8> = text.bytes().skip_while(|b| b.is_ascii_digit()).collect();
    assert_eq!(rest, b"abc4");
    let none: Vec<u32> = vec![5, 1].into_iter().take_while(|n| *n < 3).collect();
    assert!(none.is_empty());
}

fn suffix<'a>(bytes: &'a [u8], end: &[u8]) -> &'a [u8] {
    let start = bytes.len().saturating_sub(end.len());
    if bytes.get(start..) == Some(end) {
        return &bytes[..bytes.len() - end.len()];
    }
    bytes
}

#[test]
fn gets_ranges() {
    assert_eq!(suffix(b"line\r\n", b"\r\n"), b"line");
    assert_eq!(suffix(b"line", b"\n"), b"line");
    let xs = [1, 2, 3];
    assert_eq!(xs.get(1..3), Some(&[2, 3][..]));
    assert_eq!(xs.get(3..3), Some(&[][..]));
    assert_eq!(xs.get(2..4), None);
    assert_eq!(xs.get(4..), None);
    assert_eq!("h\u{e9}llo".get(0..1), Some("h"));
    assert_eq!("h\u{e9}llo".get(0..2), None);
    assert_eq!("h\u{e9}llo".get(3..), Some("llo"));
}
