include!("../prelude.rs");
// doc: df5ad9a6 borrow mut item = cart.items[0];
fn f(mut foo: Foo) {
    let car = &mut foo.items[0];
    print(&foo.car_counts()); //~ ERR E0502
    print(car);
}
