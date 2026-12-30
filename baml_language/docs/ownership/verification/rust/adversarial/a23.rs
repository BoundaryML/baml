include!("../prelude.rs");
// what: own t = c.items through a borrow mut Cursor view
// doc: reject
// rust: E0507
// kind: agree
fn f(mut xs: Vec<i32>) { let mut c = CursorV { items: &mut xs, at: 0 }; let t = *c.items; }
