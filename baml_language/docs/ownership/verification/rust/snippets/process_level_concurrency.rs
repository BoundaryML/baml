include!("../prelude.rs");
// doc: e87d6823 global_spawn |own prices| { print("saved", prices); };
fn f(xs: Vec<i32>) { std::thread::spawn(move || print(&xs)); print("this doesn't wait"); }
