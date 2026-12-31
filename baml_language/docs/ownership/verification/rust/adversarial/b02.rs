include!("../prelude.rs");
// what: spawn |own xs| { spawn { print(xs); }; }: the inner task borrows what the outer task owns
// doc: reject
// rust: E0373
// kind: agree (was HOLE 4, fixed)
fn f(xs: Vec<i32>) { std::thread::scope(|s| { s.spawn(move || { s.spawn(|| { print(&xs); }); }); }); }
