include!("../prelude.rs");
// what: f(m) -> mut int loans { m } { borrow mut n = m.lock(); loan n } (whole guard handed on)
// doc: reject
// rust: ok
// kind: doc stricter (a lock never leaves its function)
fn f(m: &Mutex<i32>) -> std::sync::MutexGuard<'_, i32> { let n = m.lock().unwrap(); n }
