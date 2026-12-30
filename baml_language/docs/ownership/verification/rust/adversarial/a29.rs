include!("../prelude.rs");
// what: scope { own a = spawn { loan foo.items[0] } }: a future holding a borrow
// doc: reject
// rust: ok
// kind: doc stricter (rule 3)
fn f(foo: Foo) { std::thread::scope(|s| { let a = s.spawn(|| &foo.items[0]); print(a.join().unwrap()); }); }
