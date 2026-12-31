include!("../prelude.rs");
// what: get(mut self) loans { mut self.items } as a method, then read foo.name (s04_04)
// doc: accept
// rust: E0502
// kind: Rust can't express it (no field-level loans); sound
impl Foo { fn get(&mut self, i: usize) -> &mut Car { &mut self.items[i] } }
fn f(mut foo: Foo) { let car = foo.get(0); print(foo.name); end(car); }
