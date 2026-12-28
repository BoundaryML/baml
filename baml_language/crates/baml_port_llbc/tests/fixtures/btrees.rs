//! `BTreeMap` and `BTreeSet`, which go in key order however they were filled.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

fn ages() -> BTreeMap<String, u32> {
    let mut m = BTreeMap::new();
    m.insert("zoe".to_string(), 30);
    m.insert("adam".to_string(), 25);
    m.insert("mia".to_string(), 41);
    m
}

#[test]
fn walks_in_key_order() {
    let m = ages();
    let mut seen = String::new();
    for (name, age) in &m {
        seen.push_str(&format!("{name}={age};"));
    }
    assert_eq!(seen, "adam=25;mia=41;zoe=30;");
    let mut again = String::new();
    for (name, age) in m.iter() {
        again.push_str(&format!("{name}={age};"));
    }
    assert_eq!(again, seen);
    assert_eq!(
        m.keys().cloned().collect::<Vec<String>>(),
        vec!["adam", "mia", "zoe"]
    );
    assert_eq!(m.values().copied().collect::<Vec<u32>>(), vec![25, 41, 30]);
    assert_eq!(m.values().sum::<u32>(), 96);
    assert_eq!(
        m.iter()
            .map(|(k, v)| format!("{k}{v}"))
            .collect::<Vec<_>>()
            .join(" "),
        "adam25 mia41 zoe30"
    );
    assert_eq!(m.keys().filter(|k| k.len() == 3).count(), 2);
    assert_eq!(m.iter().next(), Some((&"adam".to_string(), &25)));
}

#[test]
fn walks_by_value() {
    let mut out = vec![];
    for (name, age) in ages() {
        out.push((age, name));
    }
    assert_eq!(out[0], (25, "adam".to_string()));
    assert_eq!(out.len(), 3);
    let names: Vec<String> = ages().into_keys().collect();
    assert_eq!(names, vec!["adam", "mia", "zoe"]);
    let numbers: Vec<u32> = ages().into_values().collect();
    assert_eq!(numbers, vec![25, 41, 30]);
    let pairs: Vec<(String, u32)> = ages().into_iter().collect();
    assert_eq!(pairs[2], ("zoe".to_string(), 30));
}

#[test]
fn orders_keys_of_each_kind() {
    let mut m: BTreeMap<i32, char> = BTreeMap::new();
    for (k, v) in [(10, 'a'), (-3, 'b'), (2, 'c')] {
        m.insert(k, v);
    }
    assert_eq!(m.keys().copied().collect::<Vec<i32>>(), vec![-3, 2, 10]);
    let s: BTreeSet<usize> = [10, 9, 100].into_iter().collect();
    assert_eq!(s.iter().copied().collect::<Vec<usize>>(), vec![9, 10, 100]);
    let s: BTreeSet<char> = "hello".chars().collect();
    assert_eq!(s.iter().collect::<String>(), "ehlo");
    let s: BTreeSet<&str> = ["\u{ffff}", "\u{10000}", "a"].into_iter().collect();
    assert_eq!(
        s.into_iter().collect::<Vec<&str>>(),
        vec!["a", "\u{ffff}", "\u{10000}"]
    );
}

#[test]
fn extends_and_collects() {
    let mut m = ages();
    m.extend(vec![("bob".to_string(), 1), ("zoe".to_string(), 2)]);
    assert_eq!(m.len(), 4);
    assert_eq!(m.get("zoe"), Some(&2));
    assert_eq!(m.keys().next(), Some(&"adam".to_string()));
    m.extend(ages());
    assert_eq!(m["zoe"], 30);
    let squares: BTreeMap<i32, i32> = [3, 1, 3, 2].iter().map(|x| (*x, x * x)).collect();
    assert_eq!(
        squares.values().copied().collect::<Vec<i32>>(),
        vec![1, 4, 9]
    );
    // The last of two equal keys wins.
    let last: BTreeMap<&str, i32> = vec![("k", 1), ("k", 2)].into_iter().collect();
    assert_eq!((last.len(), last["k"]), (1, 2));
    let hashed: HashMap<&str, i32> = vec![("k", 1), ("k", 2)].into_iter().collect();
    assert_eq!((hashed.len(), hashed["k"]), (1, 2));
    let from = BTreeMap::from([(2, 'b'), (1, 'a')]);
    assert_eq!(from.values().collect::<String>(), "ab");
    let mut s = BTreeSet::from([3, 1]);
    s.extend([2, 3]);
    assert_eq!(s.iter().copied().collect::<Vec<i32>>(), vec![1, 2, 3]);
    let mut h: HashSet<i32> = HashSet::new();
    h.extend([2, 2, 3].iter());
    assert_eq!(h.len(), 2);
}

#[test]
fn combines_sets() {
    let a: BTreeSet<i32> = [5, 1, 3].into_iter().collect();
    let b: BTreeSet<i32> = [4, 3, 5].into_iter().collect();
    let empty: BTreeSet<i32> = BTreeSet::new();
    assert_eq!(a.union(&b).copied().collect::<Vec<i32>>(), vec![1, 3, 4, 5]);
    assert_eq!(
        a.intersection(&b).copied().collect::<Vec<i32>>(),
        vec![3, 5]
    );
    assert_eq!(a.difference(&b).copied().collect::<Vec<i32>>(), vec![1]);
    assert_eq!(b.difference(&a).copied().collect::<Vec<i32>>(), vec![4]);
    assert_eq!(
        a.symmetric_difference(&b).copied().collect::<Vec<i32>>(),
        vec![1, 4]
    );
    assert_eq!((a.union(&b).count(), a.intersection(&b).count()), (4, 2));
    assert_eq!(
        (a.difference(&b).count(), a.difference(&empty).count()),
        (1, 3)
    );
    assert_eq!(
        (empty.union(&empty).count(), empty.intersection(&a).count()),
        (0, 0)
    );
    assert!(empty.is_subset(&a) && !a.is_subset(&b) && a.is_superset(&empty));
    assert!(a.is_disjoint(&empty) && !a.is_disjoint(&b));
    let x: HashSet<i32> = [1, 2].into_iter().collect();
    let y: HashSet<i32> = [2, 3].into_iter().collect();
    assert_eq!((x.union(&y).count(), x.difference(&y).count()), (3, 1));
}

#[test]
fn ends_of_a_map() {
    let mut m = ages();
    assert_eq!(m.first_key_value(), Some((&"adam".to_string(), &25)));
    assert_eq!(m.last_key_value(), Some((&"zoe".to_string(), &30)));
    assert_eq!(m.remove("zoe"), Some(30));
    assert_eq!(m.remove("zoe"), None);
    assert_eq!(m.keys().last(), Some(&"mia".to_string()));
    let s = BTreeSet::from([3, 1]);
    assert_eq!((s.first(), s.last()), (Some(&1), Some(&3)));
    assert_eq!(BTreeSet::<i32>::new().first(), None);
}

#[test]
fn indexes() {
    let m = ages();
    assert_eq!(m["mia"], 41);
    assert_eq!(m[&"zoe".to_string()], 30);
    let h: HashMap<u8, Vec<i32>> = HashMap::from([(1, vec![4, 5])]);
    assert_eq!(h[&1][1], 5);
    assert_eq!(h[&1].len(), 2);
}

#[test]
#[should_panic]
fn index_of_an_absent_key() {
    let m = ages();
    let n = m["nobody"];
    assert!(n == n);
}

#[test]
#[should_panic]
fn index_of_an_absent_hashed_key() {
    let m: HashMap<u8, Vec<i32>> = HashMap::new();
    let n = m[&3].len();
    assert!(n == n);
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, PartialOrd, Ord)]
enum Category {
    Output,
    Input,
    Filter = 9,
    Search,
}

#[derive(Debug, PartialEq, PartialOrd)]
enum Shape {
    Dot,
    Line(u32),
}

#[test]
fn orders_by_variant() {
    use std::cmp::Ordering;

    assert!(Category::Output < Category::Input);
    assert_eq!(Category::Search.cmp(&Category::Filter), Ordering::Greater);
    assert_eq!(Category::Input as u8 + Category::Search as u8, 11);
    assert!(Shape::Dot < Shape::Line(0));
    assert!(Shape::Line(1) < Shape::Line(2));
    let mut by: BTreeMap<Category, (Vec<String>, Vec<u32>)> = BTreeMap::new();
    for (category, name) in [
        (Category::Search, "s"),
        (Category::Input, "i"),
        (Category::Output, "o"),
        (Category::Input, "j"),
    ] {
        let (names, sizes) = by.entry(category).or_default();
        names.push(name.to_string());
        sizes.push(1);
    }
    let mut seen = vec![];
    for (category, (names, sizes)) in by.iter() {
        seen.push(format!("{category:?}{}{}", names.join(""), sizes.len()));
    }
    assert_eq!(seen, ["Outputo1", "Inputij2", "Searchs1"]);
    assert_eq!(by.keys().next(), Some(&Category::Output));
    assert_eq!(by.get(&Category::Filter), None);
}

fn listed<T: std::fmt::Display>(items: impl IntoIterator<Item = T>) -> Vec<String> {
    items.into_iter().map(|x| format!("{x}")).collect()
}

fn pairs<'a>(items: impl IntoIterator<Item = (&'a String, &'a u32)>) -> String {
    items.into_iter().map(|(k, v)| format!("{k}{v}")).collect()
}

#[test]
fn given_whole_to_a_generic_function() {
    let set: BTreeSet<u32> = [3, 1, 2].into_iter().collect();
    assert_eq!(listed(&set), ["1", "2", "3"]);
    assert_eq!(listed(set), ["1", "2", "3"]);
    assert_eq!(pairs(&ages()), "adam25mia41zoe30");
    let names = ["a", "b"];
    let ages = ages();
    let zipped: Vec<_> = names.iter().zip(ages).map(|(n, (k, _))| format!("{n}{k}")).collect();
    assert_eq!(zipped, ["aadam", "bmia"]);
}
