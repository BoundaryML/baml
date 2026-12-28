//! `&mut` places inside collections: what `entry` and the `*_mut` methods
//! give, also for elements BAML copies.

use std::collections::btree_map;
use std::collections::{BTreeMap, HashMap};

#[derive(Debug, PartialEq, Default)]
struct Def {
    name: String,
    globs: Vec<String>,
}

struct Counter {
    counts: HashMap<String, usize>,
    last: Vec<i32>,
}

impl Counter {
    fn add(&mut self, word: &str) -> usize {
        let n = self.counts.entry(word.to_string()).or_insert(0);
        *n += 1;
        *n
    }
    fn bump(&mut self, word: &str) -> bool {
        if let Some(n) = self.counts.get_mut(word) {
            *n *= 10;
            return true;
        }
        false
    }
    fn raise(&mut self) -> Option<i32> {
        let last = self.last.last_mut()?;
        *last += 1;
        Some(*last)
    }
}

fn double(n: &mut usize) {
    *n *= 2;
}

#[test]
fn counts_words() {
    let mut counts: BTreeMap<&str, i32> = BTreeMap::new();
    for word in "b a b c b a".split(' ') {
        *counts.entry(word).or_insert(0) += 1;
    }
    assert_eq!(
        counts.into_iter().collect::<Vec<_>>(),
        vec![("a", 2), ("b", 3), ("c", 1)]
    );
    let mut c = Counter {
        counts: HashMap::new(),
        last: vec![1, 2],
    };
    assert_eq!((c.add("x"), c.add("x"), c.add("y")), (1, 2, 1));
    assert!(c.bump("x") && !c.bump("z"));
    assert_eq!((c.counts["x"], c.counts["y"], c.counts.len()), (20, 1, 2));
    assert_eq!((c.raise(), c.last[1]), (Some(3), 3));
    c.last.clear();
    assert_eq!(c.raise(), None);
    double(c.counts.entry("y".to_string()).or_default());
    double(c.counts.entry("w".to_string()).or_insert_with(|| 7));
    assert_eq!((c.counts["y"], c.counts["w"]), (2, 14));
}

#[test]
fn fills_shared_values() {
    let mut defs: HashMap<String, Def> = HashMap::new();
    for (name, glob) in [("rust", "*.rs"), ("c", "*.c"), ("rust", "*.toml")] {
        defs.entry(name.to_string())
            .or_insert_with(|| Def {
                name: name.to_string(),
                globs: vec![],
            })
            .globs
            .push(glob.to_string());
    }
    assert_eq!(
        defs["rust"].globs,
        vec!["*.rs".to_string(), "*.toml".to_string()]
    );
    assert_eq!((defs["c"].name.as_str(), defs.len()), ("c", 2));
    let mut groups: BTreeMap<usize, Vec<&str>> = BTreeMap::new();
    for w in ["aa", "b", "cc"] {
        groups.entry(w.len()).or_insert(vec![]).push(w);
        groups.entry(9).or_default().push(w);
    }
    assert_eq!(groups[&2], vec!["aa", "cc"]);
    assert_eq!(groups[&9].len(), 3);
    *groups.entry(2).or_default() = vec!["z"];
    assert_eq!(groups[&2], vec!["z"]);
    if let Some(g) = groups.get_mut(&1) {
        g.push("q");
    }
    if let Some(g) = groups.get_mut(&9) {
        *g = vec![];
    }
    assert_eq!((groups[&1].len(), groups[&9].len()), (2, 0));
}

#[test]
fn runs_closures_only_when_absent() {
    let mut calls = 0;
    let mut m: HashMap<i32, String> = HashMap::new();
    for k in [1, 2, 1] {
        m.entry(k).or_insert_with(|| {
            calls += 1;
            "new".to_string()
        });
    }
    assert_eq!(calls, 2);
    m.entry(3).or_insert_with_key(|k| format!("k{k}"));
    assert_eq!(m[&3], "k3");
    let mut sizes: BTreeMap<i32, Vec<i32>> = BTreeMap::new();
    for _ in 0..3 {
        sizes
            .entry(5)
            .and_modify(|v| v.push(1))
            .or_insert_with(Vec::new);
    }
    assert_eq!(sizes[&5], vec![1, 1]);
    let e: btree_map::Entry<i32, Vec<i32>> = sizes.entry(6);
    assert_eq!(*e.key(), 6);
    assert_eq!(sizes.len(), 1);
}

#[test]
fn keeps_the_key_it_was_given() {
    let mut m: HashMap<String, String> = HashMap::new();
    let mut key = "a".to_string();
    let text = m.entry(key.clone()).or_default();
    key.push('b');
    text.push_str("xy");
    text.push('z');
    assert_eq!((m["a"].as_str(), m.contains_key(&key)), ("xyz", false));
    *m.get_mut("a").unwrap() = "w".to_string();
    assert_eq!(m["a"], "w");
}

#[test]
fn writes_list_elements() {
    let mut v = vec![1u8, 2, 3];
    *v.first_mut().unwrap() = 10;
    *v.last_mut().unwrap() += 20;
    *v.get_mut(1).unwrap() *= 4;
    assert_eq!(v, vec![10, 8, 23]);
    let mut i = 0;
    if let Some(x) = v.get_mut(i) {
        i += 1;
        *x += 1;
        *x += 1;
    }
    assert_eq!((v[0], i), (12, 1));
    assert_eq!(
        (v.get_mut(3).is_none(), v.get_mut(usize::MAX)),
        (true, None)
    );
    let mut none: Vec<u8> = vec![];
    assert!(none.last_mut().is_none() && none.first_mut().is_none());
    let mut lists = vec![vec![1], vec![2]];
    lists.last_mut().unwrap().push(3);
    if let Some(l) = lists.first_mut() {
        l.clear();
    }
    assert_eq!(lists, vec![vec![], vec![2, 3]]);
    let mut words = ["a".to_string(), "b".to_string()];
    if let Some(w) = words.last_mut() {
        w.push('!');
    }
    assert_eq!(words[1], "b!");
}

#[test]
#[should_panic]
fn unwraps_an_absent_element() {
    let mut v: Vec<u8> = vec![];
    *v.last_mut().unwrap() = 1;
}

#[test]
#[should_panic]
fn unwraps_an_absent_value() {
    let mut m: HashMap<&str, i32> = HashMap::new();
    *m.get_mut("a").unwrap() += 1;
}

#[test]
#[should_panic]
fn checks_the_width() {
    let mut m: HashMap<&str, u8> = HashMap::new();
    for _ in 0..2 {
        *m.entry("a").or_insert(0) += 200;
    }
}

fn describe(n: usize, out: &mut String) {
    out.push_str(&format!("<{n}>"));
}

/// A `&mut` local lent again, as `ripgrep` collects the help of its flags.
#[test]
fn entries_lent_again() {
    let mut texts: BTreeMap<bool, String> = BTreeMap::new();
    for n in 1..=5 {
        let mut text = texts.entry(n % 2 == 0).or_insert(String::new());
        if !text.is_empty() {
            text.push(',');
        }
        describe(n, &mut text);
    }
    assert_eq!(texts[&false], "<1>,<3>,<5>");
    assert_eq!(texts[&true], "<2>,<4>");
    let mut held = vec![String::from("a"), String::from("b")];
    for mut s in held.iter_mut() {
        describe(7, &mut s);
    }
    let mut last = held.last_mut().unwrap();
    describe(8, &mut last);
    assert_eq!(held, ["a<7>", "b<7><8>"]);
}
