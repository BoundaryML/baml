include!("../prelude.rs");
// what: borrow mut g = box.lock(); borrow mut c = Cursor{items: mut g, at: 0}; loan c
// doc: accept
// rust: E0515
// kind: doc allows more (what a `loan` leaves behind waits; Rust needs a guard type that owns it)
fn f(m: &Mutex<Vec<i32>>) -> CursorV<'_> { let mut g = m.lock().unwrap(); let c = CursorV { items: &mut g, at: 0 }; c }
