include!("../prelude.rs");
// doc: 9030b7b9 borrow mut z = zip(prices, sale);
fn f(xs: Vec<i32>, ys: Vec<i32>) {
    let mut z = zip(&xs, &ys);
    let ZipV { first, second, curr } = &mut z;
    *curr += 1;
    print(first); print(second);
}
