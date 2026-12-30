include!("../prelude.rs");
// doc: 7cdd699e borrow mut lamb = rocket.crew[0];
fn f(mut foo: Foo) { let car = &mut foo.items[0]; end(car); print(&foo.items); }
