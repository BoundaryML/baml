include!("../prelude.rs");
// doc: fcf14988 class Writer {
fn f(mut xs: Vec<i32>) { let mut c = CursorV { items: &mut xs, at: 0 }; c.step(); end(c); print(&xs); }
