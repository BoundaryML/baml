include!("../prelude.rs");
// doc: 153f182f borrow mut z = zip(fuel, spare);
fn f(xs: Vec<i32>, ys: Vec<i32>) {
    let mut z = zip(&xs, &ys);
    let first = &mut *z.first; //~ ERR E0596
}
