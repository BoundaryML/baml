include!("../prelude.rs");
// doc: b9c346ae function preview(cart: Cart) -> void {
fn handle(foo: &Foo) {
    foo.register(0, "hi"); //~ ERR E0596
}
