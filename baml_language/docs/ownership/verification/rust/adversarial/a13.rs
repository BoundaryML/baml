include!("../prelude.rs");
// what: BARE SPAWN: start(foo: Foo) -> Future<int> { spawn { foo.car_counts() } }
// doc: reject
// rust: ok
// kind: doc stricter (Rust can pass a scope into a function)
fn start<'s>(s: &'s std::thread::Scope<'s, '_>, foo: &'s Foo) -> std::thread::ScopedJoinHandle<'s, usize> { s.spawn(move || foo.car_counts()) }
