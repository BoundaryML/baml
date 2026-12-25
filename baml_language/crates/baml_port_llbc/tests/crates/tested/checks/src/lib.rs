//! What only the tests of `tested` need.

/// Panics unless the lines of `text` are `lines`.
pub fn lines_are(text: &str, lines: &[&str]) {
    let found: Vec<&str> = text.lines().collect();
    assert_eq!(found, lines);
}

pub fn fail(why: &str) -> ! {
    panic!("{why}")
}

/// What `at` points to, read as BAML can't.
pub fn pointed(at: &i64) -> i64 {
    let pointer: *const i64 = at;
    // SAFETY: the pointer is of a reference.
    unsafe { *pointer }
}

/// How many of `items` are odd, each read as BAML can't. No binding has a
/// parameter of this type, so a call of it stays in Rust with its statement.
pub fn odd(items: &mut dyn Iterator<Item = i64>) -> usize {
    let is_odd = |n: &i64| {
        let pointer: *const i64 = n;
        // SAFETY: the pointer is of a reference.
        unsafe { *pointer % 2 == 1 }
    };
    items.filter(is_odd).count()
}
