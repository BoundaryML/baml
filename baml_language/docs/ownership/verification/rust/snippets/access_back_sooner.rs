include!("../prelude.rs");
// doc: 2cc17d8b borrow mut item = cart.items[0];
fn f(mut foo: Foo) { let car = &mut foo.items[0]; end(car); print(&foo.items); }
