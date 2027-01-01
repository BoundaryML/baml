include!("../prelude.rs");
// doc: 88b834f3 for (borrow mut item in cart.items) {
fn f(mut foo: Foo) { for car in &mut foo.items { car.name = "sam"; } }
