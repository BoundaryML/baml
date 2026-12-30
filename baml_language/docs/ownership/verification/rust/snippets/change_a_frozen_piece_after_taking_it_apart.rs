include!("../prelude.rs");
// doc: 6b7b2b7d borrow mut z = zip(prices, sale);
fn f(xs: Vec<i32>, ys: Vec<i32>) {
    let mut z = zip(&xs, &ys);
    let first = &mut *z.first; //~ ERR E0596
}
