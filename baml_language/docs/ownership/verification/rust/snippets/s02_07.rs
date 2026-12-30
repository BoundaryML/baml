include!("../prelude.rs");
// doc: 8d643274 function tourist(rocket: Rocket) -> void {
fn handle(foo: &Foo) {
    foo.register(0, "hi"); //~ ERR E0596
}
