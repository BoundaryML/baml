include!("../prelude.rs");
// doc: d1552ff1 own sale = prices;
fn f(xs: Vec<i32>) {
    let ys = xs;
    print(&xs); //~ ERR E0382
}
