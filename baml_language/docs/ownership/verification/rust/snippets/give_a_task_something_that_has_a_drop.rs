include!("../prelude.rs");
// doc: d8b8bc9d class Log {
struct Log { lines: Vec<i32> }
impl Drop for Log { fn drop(&mut self) { print(&self.lines); } }
fn f() {
    let mut log = Log { lines: vec![1, 2] };
    std::thread::scope(|s| { s.spawn(move || { let mut log = log; log.lines.push(3); }); });
    print("done");
}
