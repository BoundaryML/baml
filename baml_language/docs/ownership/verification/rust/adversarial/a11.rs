include!("../prelude.rs");
// what: STEAL: own old = replace(mut z, Zip{first: [], ...}) where z is a view of xs: old is an owned object made of borrows
// doc: reject
// rust: E0597
// kind: agree (was GAP, fixed)
fn keep<T: 'static>(_: T) {}
fn f(xs: Vec<i32>) { let e: &'static Vec<i32> = Box::leak(Box::new(vec![])); let mut z = zip(&xs, &xs); let old = std::mem::replace(&mut z, zip(e, e)); keep(old); }
