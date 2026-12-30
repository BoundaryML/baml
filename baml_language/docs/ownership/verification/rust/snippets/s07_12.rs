include!("../prelude.rs");
// doc: 710abe24 borrow mut z = zip(fuel, spare);
fn f(xs: Vec<i32>, ys: Vec<i32>) {
    let mut z = zip(&xs, &ys);
    let ZipV { first, second, curr } = &mut z;
    *curr += 1;
    print(first); print(second);
}
