include!("../prelude.rs");
// what: borrow mut y = x (x a borrow mut), drop x, use y
// doc: reject
// rust: E0505
// kind: agree
fn f(mut foo: Foo) { let x = &mut foo.items; let y = &mut *x; end(x); print(y); }
