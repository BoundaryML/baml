include!("../prelude.rs");
// doc: 506b76b4 match (new_items) {
fn f(mut foo: Foo, mut cars: Vec<Car>) {
    if !cars.is_empty() {
        let mut it = cars.into_iter(); let first = it.next().unwrap(); let rest: Vec<Car> = it.collect();
        foo.items.push(first);
        print(&rest);
    } else { print(&cars); }
    print(&cars); //~ ERR E0382
}
