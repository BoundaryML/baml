use std::collections::VecDeque;

/// A queue used from both ends, indexed, iterated, drained and converted.
pub fn queue() -> String {
    let mut q: VecDeque<u32> = VecDeque::new();
    q.push_back(2);
    q.push_back(3);
    q.push_front(1);
    q.push_front(0);
    let front = q.pop_front();
    let back = q.pop_back();
    q.extend([7, 8, 9]);
    q[0] += 10;
    if let Some(x) = q.get_mut(1) {
        *x *= 2;
    }
    q.insert(1, 5);
    let removed = q.remove(2);
    let missing = q.remove(99);
    q.swap(0, 1);
    let sum: u32 = q.iter().sum();
    for x in q.iter_mut() {
        *x += 1;
    }
    let drained: Vec<u32> = q.drain(1..3).collect();
    let mut words: VecDeque<String> = ["b", "c"].iter().map(|s| s.to_string()).collect();
    words.push_front("a".to_string());
    let joined: Vec<String> = words.clone().into_iter().collect();
    let contains = words.contains(&"c".to_string());
    let v: Vec<u32> = Vec::from(q.clone());
    let back_to: VecDeque<u32> = VecDeque::from(vec![4, 5]);
    format!(
        "{:?} {:?} {:?} {:?} {} {:?} {:?} {} {:?} {:?} {:?} {:?} {}",
        front, back, removed, missing, sum, drained, q, q.len(), joined, v, back_to,
        q.front(), contains
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_both_ends() {
        assert_eq!(
            queue(),
            "Some(0) Some(3) Some(4) None 40 [12, 8] [6, 9, 10] 3 [\"a\", \"b\", \"c\"] [6, 9, 10] [4, 5] Some(6) true"
        );
    }
}
