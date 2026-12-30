include!("../prelude.rs");
// doc: 6f8dff36 class Order {
struct Order { lines: Vec<i32> }
impl Order { fn add(mut self, price: i32) -> Order { self.lines.push(price); self } }
fn f() {
    let order = Order { lines: vec![] }.add(5).add(7);
    let bigger = order.add(9);
    print(&order.lines); //~ ERR E0382
}
