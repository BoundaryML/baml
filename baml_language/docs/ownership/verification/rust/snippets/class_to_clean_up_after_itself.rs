include!("../prelude.rs");
// doc: 1345763e class Log {
struct Log { lines: Vec<i32> }
impl Drop for Log { fn drop(&mut self) { print(&self.lines); } }
fn f() {
    let list = Log { lines: vec![1, 2] };
    drop(list);
}
