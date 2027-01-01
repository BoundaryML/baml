include!("../prelude.rs");
// what: a future captured by look in two tasks, both awaiting it
// doc: reject
// rust: E0507
// kind: agree
fn f(foo: Foo) { std::thread::scope(|s| { let a = s.spawn(|| foo.car_counts()); let r = &a; let x = || r.join(); }); }
