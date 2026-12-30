include!("../prelude.rs");
// doc: 0188a50c scope {
fn f(mut xs: Vec<i32>) { std::thread::scope(|s| { s.spawn(|| { xs.push(1); }); }); print(&xs); }
