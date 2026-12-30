include!("../prelude.rs");
// what: generic class holding a Mutex<T>: Shared<int> looked at as Shared<int | string>
// doc: reject
// rust: E0597
// kind: agree (was GAP, fixed)
struct Shared<T> { m: Mutex<T> }
fn put<'a>(h: &Shared<&'a str>, s: &'a str) { *h.m.lock().unwrap() = s; }
fn f() { let h: Shared<&'static str> = Shared { m: Mutex::new("a") }; { let s = String::from("b"); put(&h, &s); } let out: &'static str = *h.m.lock().unwrap(); }
