include!("../prelude.rs");
// doc: 71e544ff class Log {
// Rust accepts the spread too: `name` copies, so nothing is taken out of `log`.
struct Log { lines: Vec<i32>, name: Str }
impl Drop for Log { fn drop(&mut self) { print(&self.lines); } }
fn f() {
    let log = Log { lines: vec![1, 2], name: "sales" };
    let fresh = Log { lines: vec![], ..log };
    let Log { lines, .. } = log; //~ ERR E0509
}
