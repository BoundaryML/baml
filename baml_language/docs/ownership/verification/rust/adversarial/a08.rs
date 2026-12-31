include!("../prelude.rs");
// what: f(m) -> mut int loans { m } { borrow mut n = m.lock(); loan n } (whole guard handed on)
// doc: accept
// rust: ok
// kind: agree
fn f(m: &Mutex<i32>) -> std::sync::MutexGuard<'_, i32> { let n = m.lock().unwrap(); n }
