include!("../prelude.rs");
// doc: f09da256 own lamb = rocket.crew[0];        // error: `rocket.crew` still owns it
fn f(mut foo: Foo) {
    let car = foo.items[0]; //~ ERR E0507
    let gone = foo.items.remove(0);
}
