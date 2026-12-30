include!("../prelude.rs");
// doc: 89dea0a2 class Hangar {
struct Garage { items: Vec<Car>, name: Str }
impl Garage { fn get(&self, index: usize) -> &Car { &self.items[index] } }
