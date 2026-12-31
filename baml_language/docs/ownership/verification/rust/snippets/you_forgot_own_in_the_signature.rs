include!("../prelude.rs");
// doc: 12180062 function new_cart(item: Item) -> Cart {
fn new_foo(car: &Car) -> Foo {
    Foo { items: vec![*car], name: "garage" } //~ ERR E0507 ELSE foo_()
}
