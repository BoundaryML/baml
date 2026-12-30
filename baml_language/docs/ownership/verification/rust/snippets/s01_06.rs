include!("../prelude.rs");
// doc: bbd0e409 if (stage > 3) {
fn f(n: i32, xs: Vec<i32>) {
    if n > 3 { let ys = xs; }
    print(&xs); //~ ERR E0382
}
