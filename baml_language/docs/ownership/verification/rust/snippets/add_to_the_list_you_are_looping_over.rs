include!("../prelude.rs");
// doc: 3626349f for (borrow x in prices) {
fn f(mut xs: Vec<i32>) {
    for x in &xs {
        xs.push(*x); //~ ERR E0502
    }
}
