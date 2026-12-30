include!("../prelude.rs");
// what: loans { xs } where xs is an `own` parameter
// doc: reject
// rust: E0515
// kind: agree (was unclear, fixed)
fn f<'a>(xs: Vec<i32>) -> &'a Vec<i32> { &xs }
