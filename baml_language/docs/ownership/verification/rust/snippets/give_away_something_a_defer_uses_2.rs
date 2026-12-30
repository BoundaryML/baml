include!("../prelude.rs");
// doc: b1608309 own fuel = [1, 2];
struct Defer(Vec<i32>);
impl Drop for Defer { fn drop(&mut self) { archive(std::mem::take(&mut self.0)); } }
fn f() {
    let mut xs = Defer(vec![1, 2]);
    xs.0.push(3);
}
