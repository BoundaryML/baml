include!("../prelude.rs");
// what: LOOK CLAUSE, CHANGING RESULT: sneaky(mut a: int[]) -> mut Cursor loans { a } { borrow mut c = Cursor{items: mut a, at: 0}; loan c }; look at xs while stepping c
// doc: reject
// rust: E0502
// kind: agree (was HOLE 5, fixed)
fn sneaky<'a>(a: &'a mut Vec<i32>) -> CursorV<'a> { CursorV { items: a, at: 0 } }
fn f(mut xs: Vec<i32>) { let mut c = sneaky(&mut xs); for x in &xs { c.step(); } }
