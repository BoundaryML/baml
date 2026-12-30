include!("../prelude.rs");
// doc: 654e1cdc for (borrow x in fuel) {
fn f(mut xs: Vec<i32>) {
    for x in &xs {
        xs.push(*x); //~ ERR E0502
    }
}
