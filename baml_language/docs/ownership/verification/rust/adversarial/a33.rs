include!("../prelude.rs");
// what: LAUNDER, one task: as a03, but loops over p.l while pushing to p.r
// doc: reject
// rust: E0502
// kind: agree (was HOLE 1, fixed)
fn f(mut xs: Vec<i32>) { let l = &xs; let r = &mut xs; for x in l { r.push(*x); } }
