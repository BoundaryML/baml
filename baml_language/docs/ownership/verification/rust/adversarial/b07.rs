include!("../prelude.rs");
// what: borrow mut g = box.lock(); borrow mut c = Cursor{items: mut g, at: 0}; loan c
// doc: reject
// rust: E0515
// kind: agree
fn f(m: &Mutex<Vec<i32>>) -> CursorV<'_> { let mut g = m.lock().unwrap(); let c = CursorV { items: &mut g, at: 0 }; c }
