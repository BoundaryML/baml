#[derive(Clone, Copy)]
struct Options {
    case_insensitive: bool,
    limit: usize,
}

const STRICT: Options = Options {
    case_insensitive: false,
    limit: 3,
};
const NAMES: [&str; 2] = ["a", "bb"];

fn score(n: usize) -> usize {
    let mut opts = STRICT;
    opts.limit += n;
    let fresh = STRICT;
    let names = NAMES;
    opts.limit * 100 + fresh.limit * 10 + names[1].len() + opts.case_insensitive as usize
}

#[test]
fn uses_fresh_copies_of_constants() {
    assert_eq!(score(2), 500 + 30 + 2);
    assert_eq!(score(0), 300 + 30 + 2);
}
