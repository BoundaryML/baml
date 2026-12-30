include!("../prelude.rs");
// doc: 0cce3c06 if (quantity > 3) {
fn f(n: i32, xs: Vec<i32>) {
    if n > 3 { let ys = xs; }
    print(&xs); //~ ERR E0382
}
