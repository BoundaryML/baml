pub fn shown(c: char) -> String {
    c.escape_unicode().to_string()
}

pub fn plain(c: char) -> String {
    c.escape_default().to_string()
}

pub fn text(s: &str) -> String {
    s.escape_default().to_string()
}

pub fn both(first: Result<u8, String>, second: Result<bool, String>) -> Result<bool, String> {
    first.and(second)
}

pub fn whole(n: u64, of: u64, m: u32, by: u32) -> (bool, bool) {
    (n.is_multiple_of(of), m.is_multiple_of(by))
}

#[test]
fn escapes() {
    assert_eq!(shown('a'), "\\u{61}");
    assert_eq!(shown('\u{1b}'), "\\u{1b}");
    assert_eq!(plain('a'), "a");
    assert_eq!(plain('\n'), "\\n");
    assert_eq!(plain('\''), "\\'");
    assert_eq!(plain('\u{e9}'), "\\u{e9}");
    assert_eq!(text("a\tb\"c\\d\u{1f600}~\u{7f}"), "a\\tb\\\"c\\\\d\\u{1f600}~\\u{7f}");
}

#[test]
fn results_and() {
    assert_eq!(both(Ok(1), Ok(true)), Ok(true));
    assert_eq!(both(Err("a".into()), Ok(true)), Err("a".into()));
    assert_eq!(both(Ok(1), Err("b".into())), Err("b".into()));
    assert_eq!(both(Err("a".into()), Err("b".into())), Err("a".into()));
}

#[test]
fn multiples() {
    assert_eq!(whole(12, 4, 9, 3), (true, true));
    assert_eq!(whole(13, 4, 9, 0), (false, false));
    assert_eq!(whole(0, 0, 0, 0), (true, true));
}
