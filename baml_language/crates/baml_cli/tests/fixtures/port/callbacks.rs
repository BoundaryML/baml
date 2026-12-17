fn apply<A, F>(mut emit: A, mut lookup: F, key: &str, dst: &mut Vec<u8>)
where
    A: FnMut(usize, &mut Vec<u8>),
    F: FnMut(&str) -> Option<usize>,
{
    if let Some(i) = lookup(key) {
        emit(i, dst);
    }
}

fn render(mut pairs: Vec<(&str, usize)>, values: Vec<&str>, key: &str) -> String {
    pairs.sort_by_key(|pair| pair.0);
    let mut dst = vec![];
    dst.push(b'[');
    apply(
        |i, dst| {
            if let Some(&value) = values.get(i) {
                let bytes = value.as_bytes();
                if !bytes.is_empty() {
                    dst.extend(&bytes[..1]);
                    dst.extend(&bytes[1..]);
                }
            }
        },
        |name| {
            pairs
                .binary_search_by_key(&name, |pair| pair.0)
                .ok()
                .map(|i| pairs[i].1)
        },
        key,
        &mut dst,
    );
    dst.push(b']');
    String::from_utf8(dst).unwrap()
}

#[test]
fn captured_lookup_and_mutable_buffer() {
    assert_eq!(
        render(vec![("b", 1), ("a", 0)], vec!["first", "\u{e9}"], "b"),
        "[\u{e9}]"
    );
    assert_eq!(render(vec![("a", 0)], vec![""], "a"), "[]");
}

#[test]
fn missing_key_and_out_of_bounds() {
    assert_eq!(render(vec![], vec![], "x"), "[]");
    assert_eq!(render(vec![("a", 0)], vec!["unused"], "x"), "[]");
    assert_eq!(render(vec![("a", 4)], vec!["unused"], "a"), "[]");
}
