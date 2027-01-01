include!("../prelude.rs");
// doc: 669a35f6 scope {
fn f(mut quantity: i32, mut prices: Vec<i32>) {
    std::thread::scope(|s| {
        while quantity > 0 {
            s.spawn(|| { prices.push(1); }); //~ ERR E0499
            quantity -= 1;
        }
    });
}
