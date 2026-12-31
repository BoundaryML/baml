include!("../prelude.rs");
// what: c = Cursor{items: mut ys, at: 0} on an existing view of xs
// doc: reject
// rust: ok
// kind: doc stricter (sources are fixed when a borrow is made)
fn f(mut xs: Vec<i32>, mut ys: Vec<i32>) { let mut c = CursorV { items: &mut xs, at: 0 }; c.step(); c = CursorV { items: &mut ys, at: 0 }; c.step(); }
