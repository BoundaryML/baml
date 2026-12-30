include!("../prelude.rs");
// doc: 4d72a8a4 function broadcast(say: (int) -> void) -> void {
fn broadcast(say: &(dyn Fn(i32) + Sync)) {
    std::thread::scope(|s| { s.spawn(|| say(1)); s.spawn(|| say(2)); });
}
fn f(foo: Foo, mut total: i32) {
    broadcast(&|n| { print(&n); print(&foo); });
    broadcast(&|n| { total += n; }); //~ ERR E0594
}
