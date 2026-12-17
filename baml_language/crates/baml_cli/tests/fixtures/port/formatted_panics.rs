pub fn check(r: Result<i32, String>, name: &str) -> i32 {
    if let Err(err) = r {
        let label = format!("reader-{}", name);
        panic!("error running '{}': {}", label, err);
    }
    1
}

#[test]
fn passes_through() {
    assert_eq!(check(Ok(1), "x"), 1);
}

#[test]
#[should_panic(expected = "error running 'reader-slice': bad")]
fn reports_formatted_message() {
    check(Err("bad".to_string()), "slice");
}

#[test]
#[should_panic]
fn panics() {
    check(Err("bad".to_string()), "slice");
}
