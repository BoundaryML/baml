include!("../prelude.rs");
// doc: 87f71be4 rocket.name = "Ewe-ston";         // error: `name` is frozen
fn f(mut foo: Foo) {
    foo.name = "shop"; //~ ERR accepted:BAML-only
}
