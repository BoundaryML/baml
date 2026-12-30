include!("../prelude.rs");
// doc: 4c15fb7b own more = [0, ...prices];
fn f(mut xs: Vec<i32>, foo: Foo, car: Car, cars: Vec<Car>) {
    let more: Vec<i32> = std::iter::once(0).chain(xs.iter().copied()).collect();
    xs.push(1);
    let both: Vec<&Car> = foo.items.iter().chain([&car]).collect();
    print(&both); print(&foo);
    let all: Vec<Car> = cars.into_iter().collect();
    print(&cars); //~ ERR E0382
}
