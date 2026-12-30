include!("../prelude.rs");
// doc: 88b7f8e3 own spare = fuel;
fn f(xs: Vec<i32>) {
    let ys = xs;
    print(&xs); //~ ERR E0382
}
