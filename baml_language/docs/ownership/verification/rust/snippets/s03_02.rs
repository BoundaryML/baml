include!("../prelude.rs");
// doc: b038362c borrow a = rocket.crew;
fn f(foo: Foo) { let a = &foo.items; let b = &foo.items; print(a); print(b); print(&foo.items); end((a, b)); }
