include!("../prelude.rs");
// doc: 619c1456 function order_lines() -> int[] lends mut { } {
struct Log(Vec<i32>);
impl Drop for Log { fn drop(&mut self) { self.0.push(3); print(&self.0); } }
impl std::ops::Deref for Log { type Target = Vec<i32>; fn deref(&self) -> &Vec<i32> { &self.0 } }
fn list() -> Log { let lines = vec![1, 2]; Log(lines) }
