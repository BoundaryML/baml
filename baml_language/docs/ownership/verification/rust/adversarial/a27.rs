include!("../prelude.rs");
// what: collect a closure argument: xs.for_each((x) -> |mut out| { out.push(x) }) with x a borrowed Car
// doc: reject
// rust: E0507
// kind: agree
fn f(cars: Vec<Car>) { let mut out: Vec<Car> = vec![]; cars.iter().for_each(|x| out.push(*x)); }
