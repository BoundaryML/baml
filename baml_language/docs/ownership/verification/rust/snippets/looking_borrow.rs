include!("../prelude.rs");
// doc: 3ec0c21b borrow items = cart.items;
fn f(foo: Foo) { let items = &foo.items; print(&items.len()); }
