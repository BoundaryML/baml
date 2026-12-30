include!("../prelude.rs");
// doc: 7b398ed3 function tank() -> int[] lends mut { } {
struct Tank(Vec<i32>);
impl Drop for Tank { fn drop(&mut self) { self.0.push(3); print(&self.0); } }
impl std::ops::Deref for Tank { type Target = Vec<i32>; fn deref(&self) -> &Vec<i32> { &self.0 } }
fn tank() -> Tank { let barrels = vec![1, 2]; Tank(barrels) }
