include!("../prelude.rs");
// doc: 89b65442 function open(airlock: Mutex<Rocket>) -> mut Rocket loans { airlock } {
// The signature has no lock in it, so neither does this one. Returning a MutexGuard works in Rust (a08).
fn open(bx: &Mutex<Foo>) -> &mut Foo {
    &mut *bx.lock().unwrap() //~ ERR E0515 ELSE panic!()
}
