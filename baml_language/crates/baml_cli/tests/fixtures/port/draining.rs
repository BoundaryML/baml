#[derive(Debug)]
struct Error {
    glob: Option<String>,
    kind: u8,
}

fn churn(n: usize) -> usize {
    let mut v: Vec<usize> = (0..6).collect();
    let taken: Vec<usize> = v.drain(1..3).collect();
    let mut rest = vec![String::from("a"), String::from("bc")];
    let all: Vec<String> = rest.drain(..).rev().collect();
    let repeated = [1u8, 2].repeat(n);
    let mut words = 0;
    for (word, len) in [("x", 1usize), ("yz", 2)] {
        words += word.len() * len;
    }
    let shown = format!("{:?}", Error { glob: Some("*.rs".into()), kind: 3 });
    v.len() * 1 + taken[1] * 10 + all[0].len() * 100 + rest.len() * 1000 + repeated.len() * 10000
        + words * 100000 + shown.len() * 1000000
}

#[test]
fn drains_and_repeats() {
    let shown = "Error { glob: Some(\"*.rs\"), kind: 3 }".len();
    assert_eq!(churn(3), 4 + 20 + 200 + 0 + 60000 + 500000 + shown * 1000000);
}
