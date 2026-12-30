include!("../prelude.rs");
// doc: f06ecbb6 borrow crew = rocket.crew;
fn f(foo: Foo) { let items = &foo.items; print(&items.len()); }
