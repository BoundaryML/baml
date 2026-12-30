include!("../prelude.rs");
// what: scope { borrow c = foo; spawn { print(c); } } (borrow made inside, source outside)
// doc: reject
// rust: ok
// kind: doc stricter
fn f(foo: Foo) { std::thread::scope(|s| { let c = &foo; s.spawn(move || { print(c); }); }); }
