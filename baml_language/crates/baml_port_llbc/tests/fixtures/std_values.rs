#[test]
fn debugs_containers() {
    let some: Option<u64> = Some(3);
    let none: Option<&str> = None;
    assert_eq!(format!("{some:?} {none:?}"), "Some(3) None");
    let names = vec!["a".to_string(), "b\"".to_string()];
    assert_eq!(format!("{names:?}"), r#"["a", "b\""]"#);
    assert_eq!(format!("{:?}", vec![Some(1), None]), "[Some(1), None]");
    let empty: &[i32] = &[];
    assert_eq!(format!("{empty:?} {:?}", [1, 2]), "[] [1, 2]");
    assert_eq!(format!("{:?}", Some("x")), "Some(\"x\")");
}

fn narrow(n: u64) -> Result<u8, std::num::TryFromIntError> {
    let n = u8::try_from(n)?;
    Ok(n + 1)
}

#[test]
fn converts_integers() {
    assert_eq!(narrow(3), Ok(4));
    let err = narrow(300).unwrap_err();
    assert_eq!(
        err.to_string(),
        "number too large to fit in target type"
    );
}

fn classes(c: char) -> [bool; 5] {
    [
        c.is_ascii(),
        c.is_ascii_alphabetic(),
        c.is_ascii_alphanumeric(),
        c.is_ascii_uppercase(),
        c.is_ascii_lowercase(),
    ]
}

#[test]
fn classifies_characters() {
    assert_eq!(classes('a'), [true, true, true, false, true]);
    assert_eq!(classes('Z'), [true, true, true, true, false]);
    assert_eq!(classes('7'), [true, false, true, false, false]);
    assert_eq!(classes('\u{7f}'), [true, false, false, false, false]);
    assert_eq!(classes('\u{c9}'), [false; 5]);
}

#[test]
fn splits_lines() {
    let split = |s: &str| s.lines().collect::<Vec<_>>().join("|");
    assert_eq!(split("a\nb\r\n\nc\r"), "a|b||c\r");
    assert_eq!(split("a\u{b}b\u{2028}c\rd\n"), "a\u{b}b\u{2028}c\rd");
    assert_eq!("".lines().count(), 0);
    assert_eq!("\n".lines().count(), 1);
    assert_eq!("h\u{e9}\u{1f600}".chars().count(), 3);
    let mut rest = "abc".chars();
    rest.next();
    assert_eq!(rest.count(), 2);
}
