include!("../prelude.rs");
// doc: 2d325ed7 class Base {
struct World { cars: Vec<i32>, people: Vec<i32> }
fn f() {
    let mut w = World { cars: vec![], people: vec![] };
    std::thread::scope(|s| {
        s.spawn(|| { w.cars.push(1); });
        s.spawn(|| { w.people.push(2); });
    });
}
