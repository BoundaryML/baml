include!("../prelude.rs");
// doc: 317ea961 scope {
fn f(cars: Vec<Car>) { std::thread::scope(|s| { for car in cars { s.spawn(move || { print(&car); }); } }); }
