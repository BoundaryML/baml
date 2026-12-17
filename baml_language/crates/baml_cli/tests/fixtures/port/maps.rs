use std::collections::HashMap;
use std::sync::Arc;

struct Index {
    literals: HashMap<Vec<u8>, Vec<usize>>,
}

impl Index {
    fn add(&mut self, lit: &str, at: usize) {
        self.literals
            .entry(lit.as_bytes().to_vec())
            .or_insert(vec![])
            .push(at);
    }

    fn hits(&self, path: &[u8]) -> usize {
        match self.literals.get(path) {
            Some(hits) => hits.len(),
            None => 0,
        }
    }
}

fn tally(n: usize) -> usize {
    let mut index = Index {
        literals: HashMap::new(),
    };
    index.add("a", 0);
    index.add("b", 1);
    index.add("a", n);
    let mut names: HashMap<Arc<str>, usize> = HashMap::default();
    let old = names.insert(Arc::from("x"), n);
    let again = names.insert(Arc::from("x"), n + 1);
    let mut maybe: HashMap<String, Option<usize>> = HashMap::new();
    maybe.insert("none".to_string(), None);
    let present = maybe.get("none").is_some();
    let removed = maybe.remove("none");
    let mut sum = 0;
    for (key, hits) in &index.literals {
        sum += key.len() * hits.len();
    }
    for value in names.values() {
        sum += value;
    }
    let flags = old.is_none() as usize
        + 10 * (again == Some(n)) as usize
        + 100 * present as usize
        + 1000 * matches!(removed, Some(None)) as usize
        + 10000 * names.contains_key("x") as usize;
    index.hits(b"a") * 100000 + index.hits(b"zz") + sum + flags + maybe.len() * 7
}

#[test]
fn lowers_hash_maps_to_baml_maps() {
    assert_eq!(tally(4), 200000 + 3 + 5 + 11111);
    assert_eq!(tally(0), 200000 + 3 + 1 + 11111);
}
