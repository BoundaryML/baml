include!("../prelude.rs");
// doc: 1cf4e7cd class Wrapper {
// Rust allows this: its `drop` is checked with the borrows in the type, `&` here.
struct Wrapper<'a> { first: &'a Vec<Car>, second: &'a Vec<Car> }
impl<'a> Drop for Wrapper<'a> { fn drop(&mut self) { print(self.first); } }
fn look(a: &Vec<Car>, b: &Vec<Car>) {
    let x = Wrapper { first: a, second: b }; //~ ERR accepted:doc-stricter
}
fn f() { let (a, b) = (vec![], vec![]); let y = Wrapper { first: &a, second: &b }; }
