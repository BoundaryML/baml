include!("../prelude.rs");
// doc: e685d130 own sale = prices;
// Rust has no `binding_lifetime`. This does what each level says you may do.
fn f(prices: Vec<i32>) {
    let sale = prices;
    archive(sale);
}
