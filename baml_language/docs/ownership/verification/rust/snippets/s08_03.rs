include!("../prelude.rs");
// doc: e7b72aec for (own lamb in lambs) {
fn f(mut foo: Foo, cars: Vec<Car>) {
    for car in cars { foo.items.push(car); }
    print(&cars); //~ ERR E0382
}
