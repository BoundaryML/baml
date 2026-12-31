include!("../prelude.rs");
// what: borrow mut car = foo.items[0]; if (c) { drop car; } print(foo.items);
// doc: reject
// rust: ok
// kind: doc stricter (NLL); see a18
fn f(mut foo: Foo, c: bool) { let car = &mut foo.items[0]; if c { end(car); } print(&foo.items); }
