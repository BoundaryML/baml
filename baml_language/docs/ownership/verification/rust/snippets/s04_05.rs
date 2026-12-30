include!("../prelude.rs");
// doc: f81a36e7 borrow lamb = rocket.seat(0);
fn f(mut foo: Foo) {
    let car: &Car = get_mut(&mut foo.items, 0);
    car.name = "sam"; //~ ERR E0594
}
