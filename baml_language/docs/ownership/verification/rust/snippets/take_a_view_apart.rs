include!("../prelude.rs");
// doc: 8cc880e7 borrow mut z = Zip { first: prices, second: sale, curr: 0 };
fn f(xs: Vec<i32>, ys: Vec<i32>) {
    let mut z = ZipV { first: &xs, second: &ys, curr: 0 };
    let ZipV { first, second, curr } = &mut z;
    *curr += 1;
    print(first); print(second);
}
