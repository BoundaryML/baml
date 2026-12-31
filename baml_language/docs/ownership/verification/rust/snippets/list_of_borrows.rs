include!("../prelude.rs");
// doc: e6260abd borrow lists = [prices, sale];
fn f(mut xs: Vec<i32>, ys: Vec<i32>) {
    let lists = [&xs, &ys];
    print(lists[0]); print(&xs);
    xs.push(1); //~ ERR E0502
    print(&lists);
}
