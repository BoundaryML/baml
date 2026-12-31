include!("../prelude.rs");
// what: FUNCTION TYPES: call(f: (mut Foo, int) -> Car, mut foo: Foo) -> Car { f(mut foo, 0) }; own car = call(Foo.get, mut foo)
// doc: reject
// rust: E0308
// kind: agree (was GAP, fixed)
fn get(foo: &mut Foo, i: usize) -> &mut Car { &mut foo.items[i] }
fn call(f: fn(&mut Foo, usize) -> Car, foo: &mut Foo) -> Car { f(foo, 0) }
fn f(mut foo: Foo) { let car = call(get, &mut foo); }
