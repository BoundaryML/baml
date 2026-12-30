include!("../prelude.rs");
// doc: e5e37583 rocket.rename(0, "Baaz");         // ok: you own `rocket`
fn f(mut foo: Foo) { foo.register(0, "sam"); }
