include!("../prelude.rs");
// doc: 36d0a2e3 for (borrow mut lamb in rocket.crew) {
fn f(mut foo: Foo) { for car in &mut foo.items { car.name = "sam"; } }
