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
