include!("../prelude.rs");
// doc: 8454fb37 borrow mut writer = Writer { list: mut prices, at: 0 };
fn f(mut xs: Vec<i32>) { let mut c = CursorV { items: &mut xs, at: 0 }; *c.items = vec![7]; end(c); print(&xs); }
