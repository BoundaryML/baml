include!("../prelude.rs");
// doc: b1286528 class Log {
// Rust needs a second type for the view that owns its log.
struct Log { lines: Vec<i32> }
impl Drop for Log { fn drop(&mut self) { print(&self.lines); } }
struct Page<'a> { log: &'a Log, prices: &'a Vec<i32> }
struct PageOwning<'a> { log: Log, prices: &'a Vec<i32> }
fn f(prices: Vec<i32>) {
    let log = Log { lines: vec![1, 2] };
    let page = Page { log: &log, prices: &prices };
    end(page);
    let other = PageOwning { log: Log { lines: vec![9] }, prices: &prices };
    drop(other);
}
