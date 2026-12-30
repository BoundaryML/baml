include!("../prelude.rs");
// doc: 23d73dae class Hangar {
struct Garage { items: Vec<Car>, name: Str }
impl Garage { fn get(&self, index: usize) -> &Car { &self.items[index] } }
