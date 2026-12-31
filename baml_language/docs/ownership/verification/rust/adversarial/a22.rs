include!("../prelude.rs");
// what: ONCE + LOOK: borrow g = () -> |own xs| { archive(own xs); print(foo); }; g(); g();
// doc: reject
// rust: E0382
// kind: agree (was GAP, fixed)
fn f(xs: Vec<i32>, foo: Foo) { let g = || { archive(xs); print(&foo); }; g(); g(); }
