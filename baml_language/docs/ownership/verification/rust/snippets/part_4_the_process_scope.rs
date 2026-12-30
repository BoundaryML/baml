include!("../prelude.rs");
// doc: 611bcbe7 process_spawn |own fuel| { print("logged", fuel); };
fn f(xs: Vec<i32>) { std::thread::spawn(move || print(&xs)); print("this doesn't wait"); }
