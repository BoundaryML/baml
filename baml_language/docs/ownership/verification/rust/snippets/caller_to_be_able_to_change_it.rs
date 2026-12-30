include!("../prelude.rs");
// doc: e18c95dc function first_item(mut cart: Cart) -> Item lends mut { mut cart.items } {
fn first_item(foo: &mut Foo) -> &mut Car { &mut foo.items[0] }
fn f(mut foo: Foo) {
    let car = first_item(&mut foo);
    car.name = "vw";
}
