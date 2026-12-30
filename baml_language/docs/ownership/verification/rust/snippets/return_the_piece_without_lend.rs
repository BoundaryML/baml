include!("../prelude.rs");
// doc: 93876b0a function captain(rocket: Rocket) -> Lamb {
fn first(foo: &Foo) -> Car {
    foo.items[0] //~ ERR E0507 ELSE Car { name: "" }
}
