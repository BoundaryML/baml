include!("../prelude.rs");
// doc: f4d30552 own fuel = [1, 2];
struct Defer(Vec<i32>);
impl Drop for Defer { fn drop(&mut self) { print(&self.0); } }
fn f() {
    let mut xs = Defer(vec![1, 2]);
    xs.0.push(3);
}
