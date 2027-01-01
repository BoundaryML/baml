include!("../prelude.rs");
// what: two looks wrapped in a frozen field of a borrow mut, loaned, then changed by the caller
// doc: reject
// rust: E0596
// kind: agree
struct Looks<'a> { left: &'a Vec<i32>, right: &'a Vec<i32> }
struct Shell<'a> { two: Looks<'a>, n: i32 }
fn wrap<'a>(xs: &'a mut Vec<i32>) -> Shell<'a> { Shell { two: Looks { left: xs, right: xs }, n: 0 } }
fn f(mut xs: Vec<i32>) { let mut s = wrap(&mut xs); s.n += 1; s.two.left.push(1); }
