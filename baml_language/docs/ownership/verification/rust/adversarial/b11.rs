include!("../prelude.rs");
// what: with_open(box, mut f) { borrow mut g = box.lock(); f(mut g); }: the recommended closure form
// doc: accept
// rust: ok
// kind: agree
fn with_open(m: &Mutex<Foo>, mut f: impl FnMut(&mut Foo)) { let mut g = m.lock().unwrap(); f(&mut g); }
fn f(m: Mutex<Foo>) { let mut n = 0; with_open(&m, |foo| { foo.register(0, "x"); n += 1; }); print(&n); }
