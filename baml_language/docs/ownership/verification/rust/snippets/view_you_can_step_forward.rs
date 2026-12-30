include!("../prelude.rs");
// doc: 9394ed87 borrow mut z = Zip { first: fuel, second: spare, curr: 0 };
fn f(xs: Vec<i32>, ys: Vec<i32>) {
    let mut z = ZipV { first: &xs, second: &ys, curr: 0 };
    z.curr += 1;
    print(&xs);
    z.first.push(3); //~ ERR E0596
}
