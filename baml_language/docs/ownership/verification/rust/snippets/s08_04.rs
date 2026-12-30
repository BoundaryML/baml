include!("../prelude.rs");
// doc: 2721b4be borrow mut z = zip(fuel, spare);
fn f(xs: Vec<i32>, ys: Vec<i32>) { let mut z = zip(&xs, &ys); for (a, b) in &mut z { print(a); print(b); } }
