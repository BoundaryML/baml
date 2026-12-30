include!("../prelude.rs");
// what: GUARD: borrow mut car = m.lock().get(0); then car.name = "x" (the lock is never named)
// doc: reject
// rust: E0716
// kind: agree (was HOLE 2, fixed)
fn f(m: Mutex<Foo>) { let car = get_mut(&mut m.lock().unwrap().items, 0); car.name = "x"; }
