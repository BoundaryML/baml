include!("../prelude.rs");
// doc: 0e1bef63 scope {
fn f(mut xs: Vec<i32>) { std::thread::scope(|s| { s.spawn(|| { xs.push(1); }); }); print(&xs); }
