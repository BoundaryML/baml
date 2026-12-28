fn edit(n: u8) -> u64 {
    let mut v: Vec<u8> = vec![1, 1, 2, 3, 3, 3, 4, n];
    v.dedup();
    let mut words = vec![String::from("a"), String::from("bb"), String::from("ccc")];
    words.retain(|w| w.len() != 2);
    let mut counts = vec![1u32, 2, 3, 4];
    counts.retain_mut(|c| {
        *c *= 10;
        *c > 15
    });
    let mut more = vec![7u8, 8];
    v.append(&mut more);
    let mut pad = vec![String::from("x")];
    pad.resize(3, String::from("y"));
    let small = 200u8.saturating_add(n) as u64 + 3u8.saturating_sub(n) as u64;
    let big = u64::MAX.saturating_add(1) == u64::MAX && i64::MIN.saturating_sub(1) == i64::MIN;
    v.len() as u64 + 10 * words.len() as u64 + 100 * counts.iter().sum::<u32>() as u64
        + 10000 * more.len() as u64 + 100000 * pad[2].len() as u64 + 1000000 * small + big as u64 * 1000000000
}

#[test]
fn edits_vectors_in_place() {
    assert_eq!(edit(100), 7 + 20 + 9000 + 0 + 100000 + 255000000 + 1000000000);
}
