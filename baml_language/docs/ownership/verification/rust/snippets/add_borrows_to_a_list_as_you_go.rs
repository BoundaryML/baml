include!("../prelude.rs");
// doc: 83b12bbf borrow mut lists = [prices];      // error: a list that can change owns its elements, copy `prices`
fn f(xs: Vec<i32>) {
    let mut lists = vec![&xs]; //~ ERR accepted:doc-stricter
}
