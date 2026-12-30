include!("../prelude.rs");
// doc: d8abf3b9 scope {
struct Defer<'a>(&'a mut Vec<i32>);
impl Drop for Defer<'_> { fn drop(&mut self) { self.0.push(1); } }
fn f(mut xs: Vec<i32>) {
    std::thread::scope(|s| {
        let d = Defer(&mut xs); //~ ERR E0502 @earlier
        s.spawn(|| print(&xs));
    });
}
