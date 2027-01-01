include!("../prelude.rs");
// what: f(mut a: B) -> int[] loans { mut a.b.items }; caller replaces a.b while holding it
// doc: reject
// rust: E0506
// kind: agree
struct A { b: Cursor }
fn f(mut a: A) { let r = &mut a.b.items; a.b = Cursor { items: vec![], at: 0 }; end(r); }
