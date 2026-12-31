include!("../prelude.rs");
// doc: b2582005 own Cart { items } = cart;
fn f(foo: Foo, car: Car) {
    let Foo { mut items, .. } = foo;
    items.push(car);
    print(&foo.items); //~ ERR E0382
}
