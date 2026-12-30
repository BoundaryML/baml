include!("../prelude.rs");
// doc: 7a4b3404 function first_seat(mut rocket: Rocket) -> Lamb lends mut { mut rocket.crew } {
fn first_seat(foo: &mut Foo) -> &mut Car { &mut foo.items[0] }
fn f(mut foo: Foo) {
    let car = first_seat(&mut foo);
    car.name = "vw";
}
