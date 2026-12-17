fn lookup(table: &[Option<usize>], i: usize) -> Option<Option<usize>> {
    if i < table.len() {
        Some(table[i])
    } else {
        None
    }
}

fn mark(flag: bool) -> Option<()> {
    if flag { Some(()) } else { None }
}

fn first_present(table: &[Option<usize>], i: usize) -> Option<usize> {
    let slot = lookup(table, i)?;
    slot
}

fn classify(table: &[Option<usize>], n: usize) -> usize {
    let mut score = 0;
    let mut i = 0;
    while i < n {
        score += match lookup(table, i) {
            Some(Some(v)) => v,
            Some(None) => 100,
            None => 1000,
        };
        if let Some(()) = mark(i % 2 == 0) {
            score += 10000;
        }
        if first_present(table, i).is_some() {
            score += 100000;
        }
        i += 1;
    }
    score
}

#[test]
fn distinguishes_nested_and_unit_options() {
    let table = [Some(3), None];
    assert_eq!(classify(&table, 3), 3 + 100 + 1000 + 20000 + 100000);
    assert_eq!(classify(&table, 1), 3 + 10000 + 100000);
}
