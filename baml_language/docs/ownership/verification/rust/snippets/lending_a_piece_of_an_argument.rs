include!("../prelude.rs");
// doc: 58a77d38 class Wishlist {
struct Garage { items: Vec<Car>, name: Str }
impl Garage { fn get(&self, index: usize) -> &Car { &self.items[index] } }
