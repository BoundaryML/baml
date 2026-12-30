include!("../prelude.rs");
// doc: 8b6164b7 own spare = fuel.copy();
fn f(mut xs: Vec<i32>) { let ys = xs.clone(); xs.push(1); }
