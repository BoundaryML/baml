include!("../prelude.rs");
// doc: a099fff2 borrow mut r = fuel;
fn f(mut xs: Vec<i32>) { let r = &mut xs; *r = vec![9]; end(r); print(&xs); }
