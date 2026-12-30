include!("../prelude.rs");
// what: loans { } and `loan xs`, where xs is an `own` parameter
// doc: accept
// rust: E0515
// kind: doc allows more (what a `loan` leaves behind waits; Rust needs a guard type that owns it)
fn f<'a>(xs: Vec<i32>) -> &'a Vec<i32> { &xs }
