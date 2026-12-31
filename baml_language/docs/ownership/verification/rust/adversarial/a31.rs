include!("../prelude.rs");
// what: try { archive(own xs); throw } catch { print(xs) }
// doc: reject
// rust: E0382
// kind: agree (was GAP, fixed)
fn f(xs: Vec<i32>) { let r: Result<(), ()> = (|| { archive(xs); Err(()) })(); if r.is_err() { print(&xs); } }
