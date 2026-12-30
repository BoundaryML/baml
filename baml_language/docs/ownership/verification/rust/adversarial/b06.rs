include!("../prelude.rs");
// what: foo.items[0].rename(foo.items.remove(0).name): the string argument empties the receiver's array
// doc: accept
// rust: E0499
// kind: doc looser but sound (arguments first, receiver looked up last)
impl Car { fn rename(&mut self, n: Str) { self.name = n; } }
fn f(mut foo: Foo) { foo.items[0].rename(foo.items.remove(0).name); }
