include!("../prelude.rs");
// what: same2(mut z: Zip) -> mut Zip loans { z } { loan z }: clause says look, body hands on change; caller keeps a look at z
// doc: reject
// rust: E0502
// kind: agree (was HOLE 5, fixed)
fn same2<'a, 'b>(z: &'a mut ZipV<'b, i32, i32>) -> &'a mut ZipV<'b, i32, i32> { z }
fn f(xs: Vec<i32>) { let mut z = zip(&xs, &xs); let r = same2(&mut z); let seen = &z; r.curr += 1; end(seen); }
