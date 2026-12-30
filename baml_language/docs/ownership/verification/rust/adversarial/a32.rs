include!("../prelude.rs");
// what: for (own x in c.items) { ... } through a borrow mut Cursor view
// doc: reject
// rust: E0507
// kind: agree
fn f(mut xs: Vec<i32>) { let c = CursorV { items: &mut xs, at: 0 }; for x in *c.items { archive(x); } }
