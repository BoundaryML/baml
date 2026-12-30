include!("../prelude.rs");
// doc: 754739e4 function make() -> int[] loans { } {
// A loaned local is a guard that owns the value: usable, not takeable.
struct Loaned(Vec<i32>);
impl std::ops::Deref for Loaned { type Target = Vec<i32>; fn deref(&self) -> &Vec<i32> { &self.0 } }
fn make() -> Loaned { let out = vec![1, 2]; Loaned(out) }
fn f() {
    let x = make();
    print(&*x);
    let y: Vec<i32> = *make(); //~ ERR E0507
}
