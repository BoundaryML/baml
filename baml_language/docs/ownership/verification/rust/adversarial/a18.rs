include!("../prelude.rs");
// what: as a17, with car used after on the other path
// doc: reject
// rust: E0502
// kind: agree
fn f(mut foo: Foo, c: bool) { let car = &mut foo.items[0]; if c { return; } print(&foo.items); end(car); }
