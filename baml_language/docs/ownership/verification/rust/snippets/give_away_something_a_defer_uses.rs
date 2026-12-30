include!("../prelude.rs");
// doc: 3c283b43 own prices = [1, 2];
struct Defer(Vec<i32>);
impl Drop for Defer { fn drop(&mut self) { print(&self.0); } }
fn f() {
    let xs = Defer(vec![1, 2]);
    archive(xs.0); //~ ERR E0509
}
