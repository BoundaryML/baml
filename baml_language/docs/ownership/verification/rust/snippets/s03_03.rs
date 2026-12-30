include!("../prelude.rs");
// doc: 9ef2c7d7 borrow mut lamb = rocket.crew[0];
fn f(mut foo: Foo) {
    let car = &mut foo.items[0];
    car.name = "sam";
    print(&foo.items); //~ ERR E0502
    print(car);
}
