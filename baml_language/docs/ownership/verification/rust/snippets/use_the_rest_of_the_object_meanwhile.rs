include!("../prelude.rs");
// doc: 00cf6c79 borrow mut item = cart.items[0];
fn f(mut foo: Foo) { let car = &mut foo.items[0]; print(foo.name); print(car); }
