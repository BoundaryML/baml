include!("../prelude.rs");
// doc: 7d45d4d0 class Log {
struct Log { lines: Vec<i32> }
impl Drop for Log { fn drop(&mut self) { print(&self.lines); } }
fn f() {
    let list = Log { lines: vec![1, 2] };
    drop(list);
}
