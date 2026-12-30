include!("../prelude.rs");
// doc: 6136bf54 if (quantity > 3) {
fn f(quantity: i32, prices: Vec<i32>) { if quantity > 3 { let sale = &prices; print(sale); } print(&prices); }
