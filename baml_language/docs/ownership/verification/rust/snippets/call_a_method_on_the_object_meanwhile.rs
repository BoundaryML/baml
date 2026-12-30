include!("../prelude.rs");
// doc: c32b0fc9 borrow mut lamb = rocket.crew[0];
fn f(mut foo: Foo) {
    let car = &mut foo.items[0];
    print(&foo.car_counts()); //~ ERR E0502
    print(car);
}
