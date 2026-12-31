include!("../prelude.rs");
// doc: 1beb17dc borrow mut z = Zip { first: prices, second: sale, curr: 0 };
fn f(xs: Vec<i32>, ys: Vec<i32>) {
    let mut z = ZipV { first: &xs, second: &ys, curr: 0 };
    let first = &mut *z.first; //~ ERR E0596
}
