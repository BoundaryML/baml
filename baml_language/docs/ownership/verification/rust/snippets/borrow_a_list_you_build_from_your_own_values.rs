include!("../prelude.rs");
// doc: 4e2b4b2e borrow crew = [lamb];             // error: an array owns its elements, copy `lamb`
// `own seats = [lamb]` is left out: the line above already took `lamb` in Rust.
// `&vec![car]` is legal Rust and takes `car` without saying so.
fn f(car: Car) {
    let crew = &vec![car]; //~ ERR accepted:doc-stricter
}
