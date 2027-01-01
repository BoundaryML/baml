include!("../prelude.rs");
// doc: 2fd86500 borrow mut z = zip(prices, sale);
fn f(xs: Vec<i32>, ys: Vec<i32>) { let mut z = zip(&xs, &ys); for (a, b) in &mut z { print(a); print(b); } }
