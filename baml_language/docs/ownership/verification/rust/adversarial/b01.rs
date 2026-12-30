include!("../prelude.rs");
// what: SPAWN IN A CLOSURE: scope { borrow go = (f: Foo) -> { spawn { print(f.items); }; }; go(foo); foo.register(0, "x"); }
// doc: reject
// rust: E0521
// kind: agree (was HOLE 4, fixed)
fn f(mut foo: Foo) { std::thread::scope(|s| { let go = |f: &Foo| { s.spawn(move || { print(&f.items); }); }; go(&foo); foo.register(0, "x"); }); }
