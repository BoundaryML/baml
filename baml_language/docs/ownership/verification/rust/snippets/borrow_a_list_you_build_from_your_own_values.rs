include!("../prelude.rs");
// doc: c4380551 borrow items = [item];            // error: an array owns its elements, copy `item`
// `own box = [item]` is left out: the line above already took `item` in Rust.
// `&vec![car]` is legal Rust and takes `car` without saying so.
fn f(car: Car) {
    let items = &vec![car]; //~ ERR accepted:doc-stricter
}
