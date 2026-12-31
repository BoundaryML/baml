include!("../prelude.rs");
// doc: 7517bef4 class Address {
#[derive(Clone)] struct Address { city: Str }
fn f(foo: Foo) {
    let home = Address { city: "Oslo" };
    let work = home.clone();
    let other = foo.clone(); //~ ERR E0599
}
