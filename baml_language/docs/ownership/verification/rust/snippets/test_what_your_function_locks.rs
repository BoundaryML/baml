include!("../prelude.rs");
// doc: 25140f67 borrow x = shorter(prices, sale);
// Rust has no `binding_lifetime`. This does what each level says you may do.
fn f(prices: Vec<i32>, sale: Vec<i32>) {
    let x = smallest(&prices, &sale);
    print(x); print(&sale);
    end(x);
    archive(sale);
}
