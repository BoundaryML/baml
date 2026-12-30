include!("../prelude.rs");
// doc: 51aa1df3 borrow x = fuel;
struct Defer<'a>(&'a mut Vec<i32>);
impl Drop for Defer<'_> { fn drop(&mut self) { self.0.push(1); } }
fn f(mut xs: Vec<i32>) {
    let x = &xs;
    let d = Defer(&mut xs); //~ ERR E0502
    end(x);
}
