include!("../prelude.rs");
// doc: a6d44a1d class Log {
// A loaned local is a guard that owns the value: usable, not takeable.
struct Log { lines: Vec<i32> }
impl Drop for Log { fn drop(&mut self) { print(&self.lines); } }
struct Loaned(Log);
impl std::ops::Deref for Loaned { type Target = Log; fn deref(&self) -> &Log { &self.0 } }
impl std::ops::DerefMut for Loaned { fn deref_mut(&mut self) -> &mut Log { &mut self.0 } }
fn open_log() -> Loaned { let log = Log { lines: vec![] }; Loaned(log) }
fn f() {
    let mut log = open_log();
    log.lines.push(1);
    drop(log);
}
