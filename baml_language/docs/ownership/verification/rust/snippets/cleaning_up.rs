include!("../prelude.rs");
// doc: dbd0c6ee own prices = [1, 2];
struct Defer(Vec<i32>);
impl Drop for Defer { fn drop(&mut self) { print(&self.0); } }
fn f() {
    let mut xs = Defer(vec![1, 2]);
    xs.0.push(3);
}
