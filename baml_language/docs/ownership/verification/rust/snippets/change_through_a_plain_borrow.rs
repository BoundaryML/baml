include!("../prelude.rs");
// doc: 0c851128 borrow item = cart.item(0);
fn f(mut foo: Foo) {
    let car: &Car = get_mut(&mut foo.items, 0);
    car.name = "sam"; //~ ERR E0594
}
