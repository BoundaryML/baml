include!("../prelude.rs");
// doc: ae8364bc own rocket = Rocket.new(lamb);    // error: `Rocket.new` keeps `lamb`, write `own lamb`
// A bare argument is a look, so it is `&car` here.
fn f(car: Car) {
    let foo = Foo::new(&car); //~ ERR E0308
}
