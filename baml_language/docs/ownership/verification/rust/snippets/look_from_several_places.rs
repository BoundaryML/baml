include!("../prelude.rs");
// doc: 410f7e04 borrow a = cart.items;
fn f(foo: Foo) { let a = &foo.items; let b = &foo.items; print(a); print(b); print(&foo.items); end((a, b)); }
