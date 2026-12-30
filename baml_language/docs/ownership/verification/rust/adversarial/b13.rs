include!("../prelude.rs");
// what: borrow mut f = () -> |mut g| { ... } where g is a lock; loan f
// doc: reject
// rust: ok
// kind: doc stricter (Rust moves the guard into the closure)
fn f(m: &Mutex<Foo>) -> impl FnMut() + '_ { let mut g = m.lock().unwrap(); move || g.register(0, "x") }
