include!("../prelude.rs");
// doc: 21d724d6 cart.customer = "Grace";          // error: `customer` is frozen
fn f(mut foo: Foo) {
    foo.name = "shop"; //~ ERR accepted:BAML-only
}
