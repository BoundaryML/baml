include!("../prelude.rs");
// doc: 26077dc6 class Log {
struct Log { lines: Vec<i32> }
impl Drop for Log { fn drop(&mut self) { print(&self.lines); } }
fn f() {
    let mut log = Log { lines: vec![1, 2] };
    let lines = &mut log.lines;
    lines.push(3);
    drop(log); //~ ERR E0505
    print(lines);
}
