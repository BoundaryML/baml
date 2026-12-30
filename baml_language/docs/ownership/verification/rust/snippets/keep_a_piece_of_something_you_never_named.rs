include!("../prelude.rs");
// doc: d100c625 borrow a = zip(fuel, spare).first;  // error: name what this came from first
// Rust's `first` would point at `xs` itself and outlive the pair. Here a loan's cleanup could still change it.
fn f(xs: Vec<i32>, ys: Vec<i32>) {
    let a = zip(&xs, &ys).first; //~ ERR accepted:doc-stricter
    let z = zip(&xs, &ys);
    let b = &z.first;
    print(b);
}
