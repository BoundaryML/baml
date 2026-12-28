use std::fmt;

#[derive(Debug, PartialEq)]
struct Celsius(i64);

impl fmt::Display for Celsius {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}C", self.0)
    }
}

fn halve(n: i64) -> Result<i64, String> {
    if n % 2 == 0 { Ok(n / 2) } else { Err(format!("{n} is odd")) }
}

fn byte(n: u32) -> Option<u8> {
    u8::try_from(n).ok()
}

#[test]
fn option_combinators() {
    let x: Option<i64> = Some(4);
    assert_eq!(x.map(|v| v + 1), Some(5));
    assert_eq!(x.and_then(|v| if v > 10 { Some(v) } else { None }), None);
    assert_eq!(x.map_or(0, |v| v * 2), 8);
    let none: Option<i64> = None;
    assert_eq!(none.unwrap_or_else(|| 7), 7);
    assert_eq!(x.filter(|v| *v > 3), Some(4));
    assert_eq!(none.ok_or("missing".to_string()), Err("missing".to_string()));
}

#[test]
fn result_combinators() {
    assert_eq!(halve(8).map(|v| v + 1), Ok(5));
    assert_eq!(halve(3).map_err(|e| e.len() as i64), Err(8));
    assert_eq!(halve(3).ok(), None);
    assert_eq!(halve(4).unwrap_or(0), 2);
}

#[test]
fn integer_widths() {
    assert_eq!(byte(255), Some(255));
    assert_eq!(byte(256), None);
    assert_eq!(250u8.checked_add(10), None);
    assert_eq!(250u8.wrapping_add(10), 4);
    assert_eq!(250u8.saturating_add(10), 255);
    assert_eq!(0usize.wrapping_sub(1), usize::MAX);
    let wide: u64 = u64::from(7u32);
    assert_eq!(wide, 7);
    assert_eq!(std::cmp::min(3, 9), 3);
    assert_eq!(std::cmp::max(3, 9), 9);
}

#[test]
fn replace_and_take() {
    let mut slot = Some(1i64);
    let old = slot.take();
    assert_eq!(old, Some(1));
    assert_eq!(slot, None);
    let mut n = 5i64;
    let prev = std::mem::replace(&mut n, 6);
    assert_eq!(prev + n, 11);
    let d: i64 = Default::default();
    assert_eq!(d, 0);
}

#[test]
fn display_formats_through_fmt() {
    assert_eq!(Celsius(21).to_string(), "21C");
    assert_eq!(format!("it is {}", Celsius(3)), "it is 3C");
}

#[test]
fn iterator_adapters() {
    let xs = vec![10i64, 20, 30];
    let mut weighted = 0i64;
    for (i, x) in xs.iter().enumerate() {
        weighted += (i as i64) * x;
    }
    assert_eq!(weighted, 80);
    let ys = [1i64, 2];
    let mut dot = 0i64;
    for (a, b) in xs.iter().zip(ys.iter()) {
        dot += a * b;
    }
    assert_eq!(dot, 50);
    let mut total = 0i64;
    for i in 1..=4i64 {
        total += i;
    }
    assert_eq!(total, 10);
    let mut v = vec![1i64, 3];
    v.insert(1, 2);
    assert_eq!(v, vec![1, 2, 3]);
    let mut dst = [0i64; 3];
    dst.copy_from_slice(&v);
    assert_eq!(dst[2], 3);
}

#[test]
fn maps_and_sets() {
    let mut m: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    assert_eq!(m.insert("a".to_string(), 1), None);
    assert_eq!(m.insert("a".to_string(), 2), Some(1));
    assert_eq!(m.get("a"), Some(&2));
    assert!(m.contains_key("a"));
    assert_eq!(m.len(), 1);
    let mut s: std::collections::HashSet<i64> = std::collections::HashSet::new();
    assert!(s.insert(3));
    assert!(!s.insert(3));
    assert!(s.contains(&3));
    assert!(s.remove(&3));
    assert!(s.is_empty());
}

fn window(len: usize) -> std::ops::Range<usize> {
    1..len - 1
}

#[test]
fn range_values() {
    let xs = vec![5i64, 6, 7, 8];
    let r = window(xs.len());
    assert_eq!(r.start, 1);
    assert_eq!(xs[r.clone()].len(), 2);
    let mut sum = 0i64;
    for i in r {
        sum += xs[i];
    }
    assert_eq!(sum, 13);
    assert_eq!('B' as u32, 66);
}

#[test]
fn small_gaps() {
    let none: Option<u32> = None;
    assert_eq!(none.or_else(|| Some(3)), Some(3));
    assert_eq!(Some(1).or_else(|| Some(3)), Some(1));
    assert_eq!(none.or_else(|| None), None);
    assert_eq!(std::ffi::OsStr::new("a\u{e9}").as_encoded_bytes().len(), 3);
    let parts: Vec<std::path::PathBuf> = std::env::split_paths("/a:/b/c::d").collect();
    assert_eq!(parts.len(), 4);
    assert_eq!(parts[1], std::path::PathBuf::from("/b/c"));
    let mut n = 0;
    for p in std::env::split_paths("/x:/y") { if p.is_absolute() { n += 1; } }
    assert_eq!(n, 2);
    assert!(std::env::home_dir().is_some());
    let a = std::time::Instant::now();
    let b = std::time::Instant::now();
    assert!(b.duration_since(a) >= std::time::Duration::ZERO);
    assert_eq!(a.duration_since(b).as_secs(), 0);
    let mut buf = [0; 4];
    assert_eq!('\u{e9}'.encode_utf8(&mut buf), "\u{e9}");
    assert_eq!(buf, [195, 169, 0, 0]);
}
