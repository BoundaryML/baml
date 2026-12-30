include!("../prelude.rs");
// doc: 58c83ba1 borrow mut lamb = rocket.crew[0];
fn f(mut foo: Foo) { let car = &mut foo.items[0]; print(foo.name); print(car); }
