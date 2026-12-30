include!("../prelude.rs");
// doc: cb4c75b3 borrow lists = [own prices, sale];
// A Rust list holds either values or references, so the mix needs `Cow`-like wrapping. A tuple shows the same thing.
fn f(xs: Vec<i32>, ys: Vec<i32>) {
    let lists = (xs, &ys);
    print(&ys);
    print(&xs); //~ ERR E0382
}
