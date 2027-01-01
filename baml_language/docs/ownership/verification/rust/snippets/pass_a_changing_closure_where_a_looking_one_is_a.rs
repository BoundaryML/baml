include!("../prelude.rs");
// doc: a62382df function notify(say: (int) -> void) -> void {
fn notify(say: &(dyn Fn(i32) + Sync)) {
    std::thread::scope(|s| { s.spawn(|| say(1)); s.spawn(|| say(2)); });
}
fn f(foo: Foo, mut total: i32) {
    notify(&|n| { print(&n); print(&foo); });
    notify(&|n| { total += n; }); //~ ERR E0594
}
