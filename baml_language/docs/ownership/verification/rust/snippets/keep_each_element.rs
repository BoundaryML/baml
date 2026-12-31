include!("../prelude.rs");
// doc: a917fc0c for (own item in new_items) {
fn f(mut foo: Foo, cars: Vec<Car>) {
    for car in cars { foo.items.push(car); }
    print(&cars); //~ ERR E0382
}
