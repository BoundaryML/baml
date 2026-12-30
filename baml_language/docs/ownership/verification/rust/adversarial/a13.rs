include!("../prelude.rs");
// what: BARE SPAWN: start(foo: Foo) -> Future<int> { spawn { foo.car_counts() } }
// doc: reject
// rust: E0621
// kind: agree (was GAP, fixed)
fn start<'s>(s: &'s std::thread::Scope<'s, '_>, foo: &Foo) -> std::thread::ScopedJoinHandle<'s, usize> { s.spawn(move || foo.car_counts()) }
