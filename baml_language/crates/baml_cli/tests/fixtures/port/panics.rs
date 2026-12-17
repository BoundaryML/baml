fn digit(c: char) -> usize {
    match c {
        '0'..='9' => c as usize - '0' as usize,
        'x' => panic!("not a digit: x"),
        _ => unreachable!(),
    }
}

fn sum(n: usize) -> usize {
    let mut total = 0;
    let mut seen = 0;
    for c in "1234567x".chars() {
        if seen == n {
            break;
        }
        total += digit(c);
        seen += 1;
    }
    let checked = if total > 100 {
        unreachable!("too large")
    } else {
        total
    };
    checked
}

#[test]
fn diverges_in_value_position() {
    assert_eq!(sum(3), 6);
    assert_eq!(sum(7), 28);
}

#[test]
#[should_panic(expected = "not a digit")]
fn reports_explicit_panics() {
    sum(8);
}
