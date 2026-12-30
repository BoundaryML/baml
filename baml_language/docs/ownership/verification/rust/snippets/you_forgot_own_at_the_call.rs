include!("../prelude.rs");
// doc: a431b761 own cart = Cart.new(item);        // error: `Cart.new` keeps `item`, write `own item`
// A bare argument is a look, so it is `&car` here.
fn f(car: Car) {
    let foo = Foo::new(&car); //~ ERR E0308
}
