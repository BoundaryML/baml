include!("../prelude.rs");
// doc: 8ad70073 borrow mut item = cart.items[0];
fn f(mut foo: Foo) {
    let car = &mut foo.items[0];
    car.name = "sam";
    print(&foo.items); //~ ERR E0502
    print(car);
}
