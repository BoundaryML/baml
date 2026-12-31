include!("../prelude.rs");
// doc: 36ec1895 borrow mut r = prices;
fn f(mut xs: Vec<i32>) { let r = &mut xs; *r = vec![9]; end(r); print(&xs); }
