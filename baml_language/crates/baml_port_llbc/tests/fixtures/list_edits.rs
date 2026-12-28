//! Lists copied, resized and edited, and what reads one while it changes.

use std::path::PathBuf;
#[derive(Clone, Debug, PartialEq)]
struct Word {
    text: String,
    len: usize,
}

fn owned(words: &[Word]) -> Vec<Word> {
    words.iter().cloned().collect()
}

#[test]
fn clones_items() {
    let words = vec![
        Word {
            text: "a".to_string(),
            len: 1,
        },
        Word {
            text: "bc".to_string(),
            len: 2,
        },
    ];
    let mut copies = owned(&words);
    copies[0].len = 9;
    assert_eq!(
        (words[0].len, copies[0].len, copies[1].text.as_str()),
        (1, 9, "bc")
    );
    let mut long: Vec<Word> = words.iter().filter(|w| w.len > 1).cloned().collect();
    long[0].text.push('!');
    assert_eq!(
        (words[1].text.as_str(), long[0].text.as_str()),
        ("bc", "bc!")
    );
    for mut w in words.iter().cloned() {
        w.len += 1;
        assert!(w.len > 1);
    }
    assert_eq!(words[0].len, 1);
    let grid = vec![vec![1], vec![2]];
    let mut other: Vec<Vec<i32>> = grid.iter().cloned().collect();
    other[0].push(5);
    assert_eq!(grid[0].len(), 1);
}

#[test]
fn names_a_conversion() {
    let names: Vec<String> = ["a", "b"].iter().copied().map(String::from).collect();
    assert_eq!(names, vec!["a", "b"]);
    let names: Vec<String> = ["a", "b"].into_iter().map(Into::into).collect();
    assert_eq!(names.len(), 2);
    let paths: Vec<PathBuf> = ["x/y"].iter().map(PathBuf::from).collect();
    assert_eq!(paths[0].file_name().and_then(|n| n.to_str()), Some("y"));
    assert_eq!(
        ["a", "bcd"]
            .iter()
            .map(|s| s.len())
            .map(u64::try_from)
            .filter(|r| r.is_ok())
            .count(),
        2
    );
}

#[test]
fn what_is_left() {
    let mut it = vec![1, 2, 3].into_iter();
    assert_eq!((it.next(), it.as_slice()), (Some(1), &[2, 3][..]));
    let xs = [4, 5];
    let mut it = xs.iter();
    it.next();
    assert_eq!((it.as_slice(), xs.len()), (&[5][..], 2));
}

#[test]
fn resizes() {
    let mut v = vec![1, 2];
    v.resize(4, 7);
    assert_eq!(v, vec![1, 2, 7, 7]);
    v.resize(1, 9);
    assert_eq!(v, vec![1]);
    v.resize(1, 9);
    v.resize(0, 9);
    assert!(v.is_empty());
    let mut rows = vec![vec![0u8]];
    rows.resize(3, vec![1]);
    rows[1].push(2);
    assert_eq!(rows, vec![vec![0], vec![1, 2], vec![1]]);
}

#[test]
fn edits_at_an_index() {
    let mut v = vec![1, 2, 3];
    assert_eq!((v.remove(0), v.remove(1)), (1, 3));
    v.insert(1, 8);
    v.insert(0, 9);
    assert_eq!(v, vec![9, 2, 8]);
    v.truncate(usize::MAX);
    assert_eq!(v.iter().take(usize::MAX).skip(1).count(), 2);
    assert_eq!(
        (
            v.get(0usize.wrapping_sub(1)),
            v.get(2),
            v.iter().skip(usize::MAX).next()
        ),
        (None, Some(&8), None)
    );
    let parts = vec![PathBuf::from("a//b")];
    assert!(parts.contains(&PathBuf::from("a/b")) && !parts.contains(&PathBuf::from("a")));
}

#[test]
#[should_panic]
fn inserts_past_the_end() {
    let mut v = vec![1, 2];
    v.insert(3, 1);
}

#[test]
#[should_panic]
fn removes_past_the_end() {
    let mut v = vec![1, 2];
    v.remove(2);
}

#[test]
#[should_panic]
fn copies_another_length() {
    let mut v = [1, 2];
    v.copy_from_slice(&[1]);
}

fn grow(v: &mut Vec<i32>) -> i32 {
    v.push(1);
    0
}

fn triple(a: usize, b: i32, c: usize) -> (usize, i32, usize) {
    (a, b, c)
}

#[test]
fn reads_a_length_before_it_changes() {
    let mut v = vec![1, 2];
    let seen = triple(
        v.len(),
        {
            grow(&mut v);
            1
        },
        v.len(),
    );
    assert_eq!(seen, (2, 1, 3));
    let seen = triple(
        v.len(),
        {
            for i in 0..3 {
                v.push(i);
            }
            1
        },
        v.len(),
    );
    assert_eq!(seen, (3, 1, 6));
}

struct Slot {
    x: i32,
}

fn slot(s: &mut Slot) -> &mut i32 {
    &mut s.x
}

#[test]
fn returns_a_reference() {
    assert_eq!(*slot(&mut Slot { x: 4 }), 4);
}

#[test]
fn takes_pairs_apart() {
    let mut out = vec![];
    for (name, age) in vec![("a".to_string(), 1), ("b".to_string(), 2)] {
        out.push((age, name));
    }
    assert_eq!(out[1], (2, "b".to_string()));
}

fn part(items: &[i32], from: usize, to: usize) -> Vec<i32> {
    items[from..to].to_vec()
}

#[test]
fn ranges() {
    let items = [1, 2, 3];
    assert_eq!(part(&items, 1, 3), [2, 3]);
    assert_eq!(part(&items, 3, 3), []);
    assert_eq!(items[2..], [3]);
    assert_eq!(items[..1], [1]);
}

#[test]
#[should_panic]
fn range_ends_past_the_list() {
    part(&[1, 2, 3], 1, 4);
}

#[test]
#[should_panic]
fn range_ends_before_its_start() {
    part(&[1, 2, 3], 2, 1);
}

#[test]
#[should_panic]
fn range_starts_past_the_list() {
    let items = part(&[1, 2, 3], 0, 2);
    assert!(items[3..].is_empty());
}

#[derive(Debug, PartialEq)]
struct Entry {
    path: PathBuf,
    size: u32,
}

#[test]
fn derived_equality_compares_paths_by_component() {
    let entry = |path: &str, size| Entry {
        path: PathBuf::from(path),
        size,
    };
    assert!(entry("a//b/", 1) == entry("a/b", 1));
    assert!(entry("a/b", 2) != entry("a/b", 1));
}

struct Out {
    bytes: Vec<u8>,
}

fn write_all(dest: &mut Vec<u8>, root: &str, env: Option<&str>) {
    dest.extend_from_slice(root.as_bytes());
    dest.extend(env.unwrap_or("-").bytes());
    let mut more = vec![b'!'];
    dest.append(&mut more);
    assert!(more.is_empty());
}

#[test]
fn extends_in_place() {
    let mut out = Out { bytes: vec![] };
    write_all(&mut out.bytes, "a", Some("b"));
    write_all(&mut out.bytes, "c", None);
    assert_eq!(out.bytes, b"ab!c-!");
}
