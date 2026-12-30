include!("../prelude.rs");
// doc: bf508000 own item = cart.items[0];         // error: `cart.items` still owns it
fn f(mut foo: Foo) {
    let car = foo.items[0]; //~ ERR E0507
    let gone = foo.items.remove(0);
}
