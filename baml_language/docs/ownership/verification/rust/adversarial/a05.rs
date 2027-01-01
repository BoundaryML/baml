include!("../prelude.rs");
// what: GUARD: f(m: Mutex<Foo>) -> mut Car loans { m } { loan m.lock().items[0] }
// doc: reject
// rust: E0515
// kind: agree (was HOLE 2, fixed)
fn car(m: &Mutex<Foo>) -> &mut Car { &mut m.lock().unwrap().items[0] }
