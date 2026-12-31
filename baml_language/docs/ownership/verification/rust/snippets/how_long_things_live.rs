include!("../prelude.rs");
// doc: 549fd9e0 borrow items = cart.items;        // source of `items`: `cart.items`
fn f(mut foo: Foo, car: Car) {
    let items = &foo.items;
    let first = &items[0];
    foo.items.push(car); //~ ERR E0502
    print(first);
}
