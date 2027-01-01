include!("../prelude.rs");
// doc: 5514d481 scope {
fn f(cars: Vec<Car>) { std::thread::scope(|s| { for car in cars { s.spawn(move || { print(&car); }); } }); }
