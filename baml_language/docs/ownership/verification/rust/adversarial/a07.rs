include!("../prelude.rs");
// what: borrow mut g = m.lock(); borrow mut car = g.items[0]; drop g; car.name = "x"
// doc: reject
// rust: E0505
// kind: agree
fn f(m: Mutex<Foo>) { let mut g = m.lock().unwrap(); let car = &mut g.items[0]; drop(g); car.name = "x"; }
