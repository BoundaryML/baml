include!("../prelude.rs");
// doc: b8b4829c borrow mut z = Zip { first: prices, second: sale, curr: 0 };
fn f(xs: Vec<i32>, ys: Vec<i32>) {
    let mut z = ZipV { first: &xs, second: &ys, curr: 0 };
    z.curr += 1;
    print(&xs);
    z.first.push(3); //~ ERR E0596
}
