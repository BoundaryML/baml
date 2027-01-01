include!("../prelude.rs");
// what: own tick = () -> |own c| { c.step(); } (a closure changing what it owns)
// doc: reject
// rust: ok
// kind: doc stricter
fn f(mut c: Cursor) { let mut tick = move || { c.at += 1; }; tick(); tick(); }
