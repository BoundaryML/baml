include!("../prelude.rs");
// what: xs.push(xs.length()): receiver lent for change, argument looks
// doc: accept
// rust: ok
// kind: agree (was doc stricter, fixed)
fn f(mut xs: Vec<usize>) { xs.push(xs.len()); }
