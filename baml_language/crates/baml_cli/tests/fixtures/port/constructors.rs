#[derive(Clone, Copy, PartialEq, Debug)]
struct Id(u32);

#[derive(PartialEq, Debug)]
enum Hit {
    Match(Id),
    None,
}

fn build(n: u32) -> u32 {
    let ids: Vec<Id> = (0..n).map(Id).collect();
    let hits: Vec<Hit> = ids.iter().copied().map(Hit::Match).collect();
    let wrapped: Vec<Option<u32>> = (1..3).map(Some).collect();
    let text: Vec<String> = ["a", "b"].iter().map(|s| s.to_string()).map(String::from).collect();
    let last = match hits.last() {
        Some(Hit::Match(Id(k))) => *k,
        _ => 99,
    };
    ids.len() as u32 * 1000 + last * 100 + wrapped.iter().flatten().sum::<u32>() * 10 + text.len() as u32
        + (hits.first() == Some(&Hit::None)) as u32
}

#[test]
fn passes_constructors_as_functions() {
    assert_eq!(build(4), 4000 + 300 + 30 + 2);
}
