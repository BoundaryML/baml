include!("../prelude.rs");
// what: spawn |mut xs| inside a loop in a scope: the same line twice
// doc: reject
// rust: E0499
// kind: agree
fn f(mut xs: Vec<i32>) { std::thread::scope(|s| { for i in 0..2 { s.spawn(|| { xs.push(1); }); } }); }
