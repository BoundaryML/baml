include!("../prelude.rs");
// doc: f8f8a3a1 borrow look = item;
// Rust allows a list of references. The list just can't outlive them.
fn f(car: Car) {
    let look = &car;
    let boxed = vec![look]; //~ ERR accepted:doc-stricter
}
