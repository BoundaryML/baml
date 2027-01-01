include!("../prelude.rs");
// doc: fc0c7dc9 function count_items(cart: Cart) -> int {
fn total(foo: &Foo) -> usize { foo.car_counts() }
fn f(mut foo: Foo) { let n = total(&foo); foo.register(0, "sam"); }
