include!("../prelude.rs");
// doc: 55b8fd78 fuel.for_each((x) -> |mut thrust| { thrust += x; });
fn f(xs: Vec<i32>) { let mut total = 0; for_each(&xs, |x| { total += x; }); print(&total); }
