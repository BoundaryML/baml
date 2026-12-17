use std::cmp::Ordering;

/// Lexicographic comparison of slices whose elements compare through `Ord`,
/// which must look past equal leading elements.
pub fn compare() -> String {
    let a = vec!["a".to_string(), "b".to_string()];
    let b = vec!["a".to_string(), "c".to_string()];
    let c = vec!["a".to_string()];
    let results: Vec<Ordering> = vec![a.cmp(&b), b.cmp(&a), a.cmp(&a), c.cmp(&a), a.as_slice().cmp(&c[..])];
    let mut words = vec!["pear", "apple", "fig", "apple"];
    words.sort();
    format!("{:?} {:?}", results, words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_past_equal_prefixes() {
        assert_eq!(compare(), "[Less, Greater, Equal, Less, Greater] [\"apple\", \"apple\", \"fig\", \"pear\"]");
    }
}
