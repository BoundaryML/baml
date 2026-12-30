include!("../prelude.rs");
// doc: 59dab052 borrow z = Zip { first: fuel, second: spare, curr: 0 };
fn f(mut xs: Vec<i32>, ys: Vec<i32>) {
    let z = ZipV { first: &xs, second: &ys, curr: 0 };
    print(z.first);
    xs.push(1); //~ ERR E0502
    end(z);
}
