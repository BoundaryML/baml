include!("../prelude.rs");
// doc: 320cec69 class Report {
// Rust's `drop` borrows `self`, so it rejects this because `self` is not its own to give.
struct Report { lines: Vec<i32> }
impl Drop for Report {
    fn drop(&mut self) {
        let kept = *self; //~ ERR E0507 ELSE let kept = &*self;
        print(&kept.lines);
    }
}
