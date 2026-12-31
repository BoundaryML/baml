include!("../prelude.rs");
// what: next(mut self) -> (T, T) loans { self.first, self.second } on an OWNED Zip, then z.curr += 1 while holding the pair
// doc: accept
// rust: E0503
// kind: Rust can't express it (no field-level loans); sound, `first` is frozen
impl<T, U> Zip<T, U> { fn next(&mut self) -> (&T, &U) { self.curr += 1; (&self.first[0], &self.second[0]) } }
fn f(mut z: Zip<i32, i32>) { let p = z.next(); z.curr += 1; end(p); }
