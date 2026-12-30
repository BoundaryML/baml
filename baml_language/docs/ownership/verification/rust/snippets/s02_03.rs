include!("../prelude.rs");
// doc: 7561c4a0 function new_rocket(lamb: Lamb) -> Rocket {
fn new_foo(car: &Car) -> Foo {
    Foo { items: vec![*car], name: "garage" } //~ ERR E0507 ELSE foo_()
}
