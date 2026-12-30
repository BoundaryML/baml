include!("../prelude.rs");
// what: VARIANCE: Mutex<Str-that-lives-forever> looked at as Mutex<shorter>, short value written in (stands for Mutex<int> passed as Mutex<int|string>)
// doc: reject
// rust: E0597
// kind: agree (was HOLE 3, fixed)
fn put<'a>(m: &Mutex<&'a str>, s: &'a str) { *m.lock().unwrap() = s; }
fn f() { let m: Mutex<&'static str> = Mutex::new("a"); { let s = String::from("b"); put(&m, &s); } let out: &'static str = *m.lock().unwrap(); }
