include!("../prelude.rs");
// doc: 6e93a9c5 borrow mut pump = Pump { tank: mut fuel, at: 0 };
fn f(mut xs: Vec<i32>) { let mut c = CursorV { items: &mut xs, at: 0 }; *c.items = vec![7]; end(c); print(&xs); }
