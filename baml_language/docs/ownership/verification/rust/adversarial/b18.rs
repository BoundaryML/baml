include!("../prelude.rs");
// what: borrow mut q = t where t is a plain borrow; then loan q as changeable
// doc: reject
// rust: E0596
// kind: agree
fn g<'a>(xs: &'a mut Vec<i32>) -> &'a mut Vec<i32> { let t = &*xs; let q = &mut *t; q }
