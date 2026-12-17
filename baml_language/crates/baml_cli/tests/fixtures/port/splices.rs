/// `Vec::splice` over ranges of each kind, with the removed elements
/// collected, dropped unread, and partly read.
pub fn splice() -> String {
    let mut v = vec![1, 2, 3, 4, 5];
    let removed: Vec<i32> = v.splice(1..3, [10, 20, 30]).collect();
    let mut w = vec!["a".to_string(), "b".to_string()];
    w.splice(..1, vec!["x".to_string(), "y".to_string()]);
    let mut e: Vec<u8> = vec![7, 8];
    e.splice(2.., std::iter::empty());
    e.splice(..=0, std::iter::once(9));
    let mut p = vec![1, 2, 3, 4];
    let first = p.splice(1.., [0]).next();
    format!("{:?} {:?} {:?} {:?} {:?} {:?}", v, removed, w, e, p, first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splices_ranges() {
        assert_eq!(
            splice(),
            "[1, 10, 20, 30, 4, 5] [2, 3] [\"x\", \"y\", \"b\"] [9, 8] [1, 0] Some(2)"
        );
    }
}
