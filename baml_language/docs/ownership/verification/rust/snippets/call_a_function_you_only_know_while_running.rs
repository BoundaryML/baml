include!("../prelude.rs");
// doc: 9017e2c3 function run(f: SharedFunction, mut cart: Cart) -> void {
// The argument list a dynamic call makes, written out by hand.
use std::any::Any;
enum Arg<'a> { Owns(Box<dyn Any>), BorrowMut(&'a mut dyn Any), Borrows(&'a dyn Any) }
fn run(f: &dyn Fn(Vec<Arg<'_>>) -> Result<Box<dyn Any>, String>, cart: &mut Foo) {
    f(vec![Arg::BorrowMut(cart), Arg::Owns(Box::new(3i32))]).unwrap();
    print(cart);
}
