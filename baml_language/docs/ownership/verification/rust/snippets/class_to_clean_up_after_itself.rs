include!("../prelude.rs");
// doc: 7d7151f6 class Tank {
struct Tank { barrels: Vec<i32> }
impl Drop for Tank { fn drop(&mut self) { print(&self.barrels); } }
fn f() {
    let tank = Tank { barrels: vec![1, 2] };
    drop(tank);
}
