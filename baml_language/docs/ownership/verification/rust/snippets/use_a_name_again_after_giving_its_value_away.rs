include!("../prelude.rs");
// doc: 53b425ee own sale = prices;
// Rust would let the old name be filled again. Here it stays dead, because a `defer` may still run.
fn f(mut xs: Vec<i32>) {
    let ys = xs;
    xs = vec![9]; //~ ERR accepted:doc-stricter
    let xs = vec![9];
    print(&xs); print(&ys);
}
