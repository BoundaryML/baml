include!("../prelude.rs");
// doc: c03430e8 process_spawn |own prices| { print("saved", prices); };
fn f(xs: Vec<i32>) { std::thread::spawn(move || print(&xs)); print("this doesn't wait"); }
