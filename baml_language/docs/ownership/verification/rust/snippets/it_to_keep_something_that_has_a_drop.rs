include!("../prelude.rs");
// doc: e5d8840b class Log {
struct Log { lines: Vec<i32> }
impl Drop for Log { fn drop(&mut self) { print(&self.lines); } }
fn f() {
    let log = Log { lines: vec![1, 2] };
    let show = move || print(&log.lines);
    show();
    show();
    drop(show);
}
