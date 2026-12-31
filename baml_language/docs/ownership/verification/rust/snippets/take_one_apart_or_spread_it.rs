include!("../prelude.rs");
// doc: 71e544ff class Log {
// Rust refuses the spread too (E0509 is about the type), so the copied field is written out.
struct Log { lines: Vec<i32>, name: Str }
impl Drop for Log { fn drop(&mut self) { print(&self.lines); } }
fn f() {
    let log = Log { lines: vec![1, 2], name: "sales" };
    let fresh = Log { lines: vec![], name: log.name };
    let Log { lines, .. } = log; //~ ERR E0509
}
