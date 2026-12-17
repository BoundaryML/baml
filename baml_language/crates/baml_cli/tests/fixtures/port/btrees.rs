use std::collections::{BTreeMap, BTreeSet};

/// A word count kept in key order, with lookups through `Borrow`, the
/// entry API, ranges, removal and a set.
pub fn tally() -> String {
    let mut counts: BTreeMap<String, u32> = BTreeMap::new();
    for word in "b a c a b a".split(' ') {
        *counts.entry(word.to_string()).or_insert(0) += 1;
    }
    let a = counts.get("a").copied();
    let missing = counts.get("z").is_none();
    let replaced = counts.insert("c".to_string(), 10);
    if let Some(b) = counts.get_mut("b") {
        *b += 100;
    }
    counts.entry("d".to_string()).and_modify(|n| *n += 1).or_insert(7);
    let keys: Vec<String> = counts.keys().cloned().collect();
    let in_range: Vec<(String, u32)> = counts.range("b".to_string().."d".to_string()).map(|(k, v)| (k.clone(), *v)).collect();
    let removed = counts.remove("a");
    let first = counts.first_key_value().map(|(k, v)| format!("{k}={v}"));
    let last = counts.pop_last();
    let total: u32 = counts.values().sum();
    counts.retain(|_, n| *n > 50);

    let mut numbers: BTreeMap<i32, &str> = [(3, "c"), (1, "a"), (2, "b"), (1, "x")].into_iter().collect();
    let back: Vec<i32> = numbers.keys().rev().cloned().collect();
    let up_to: Vec<i32> = numbers.range(..=2).map(|(k, _)| *k).collect();
    let mut more = BTreeMap::new();
    more.insert(5, "e");
    more.insert(2, "B");
    numbers.append(&mut more);
    let copy = numbers.clone();

    let mut set: BTreeSet<u8> = BTreeSet::new();
    for n in [5, 1, 4, 1, 3] {
        set.insert(n);
    }
    let has = set.contains(&4);
    set.remove(&5);
    let ordered: Vec<u8> = set.iter().copied().collect();

    format!(
        "{:?} {} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {} {:?} | {:?} {:?} {:?} {} | {} {:?}",
        a, missing, replaced, keys, in_range, removed, first, last, counts, total, numbers.len(),
        back, up_to, copy, more.len(), has, ordered
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_key_order() {
        assert_eq!(
            tally(),
            "Some(3) true Some(1) [\"a\", \"b\", \"c\", \"d\"] [(\"b\", 102), (\"c\", 10)] Some(3) Some(\"b=102\") Some((\"d\", 7)) {\"b\": 102} 112 4 | [3, 2, 1] [1, 2] {1: \"x\", 2: \"B\", 3: \"c\", 5: \"e\"} 0 | true [1, 3, 4]"
        );
    }
}
