include!("../prelude.rs");
// doc: 00957f84 own old = cart.items.take_all();  // ok: `cart.items` is now `[]`
fn f(mut foo: Foo) {
    let old = std::mem::take(&mut foo.items);
    let part = foo.items; //~ ERR accepted:doc-stricter
}
