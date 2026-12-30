include!("../prelude.rs");
// doc: 9240f779 borrow mut lists = [prices];      // error: a list that can change owns its elements, clone `prices`
fn f(xs: Vec<i32>) {
    let mut lists = vec![&xs]; //~ ERR accepted:doc-stricter
}
