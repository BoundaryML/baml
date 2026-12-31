include!("../prelude.rs");
// doc: 29d9953c defer { print(prices); }
// Rust has no `binding_lifetime`. This does what each level says you may do.
fn f(mut prices: Vec<i32>) {
    struct Defer<'a>(&'a mut Vec<i32>);
    impl<'a> Drop for Defer<'a> { fn drop(&mut self) { print(self.0); } }
    let d = Defer(&mut prices);
    d.0.push(1);
}
