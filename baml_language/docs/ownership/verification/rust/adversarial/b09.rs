include!("../prelude.rs");
// what: borrow f = self.first; self = Zip{...}; loan f
// doc: reject
// rust: E0506
// kind: agree
impl<T> Zip<T, T> { fn g(&mut self) -> &Vec<T> { let f = &self.first; *self = Zip { first: vec![], second: vec![], curr: 0 }; f } }
