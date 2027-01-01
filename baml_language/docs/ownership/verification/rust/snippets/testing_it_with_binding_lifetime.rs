include!("../prelude.rs");
// doc: 2581e589 borrow mut items = cart.items;
// Rust has no `binding_lifetime`. This does what each level says you may do.
fn f(mut foo: Foo) {
    let items = &mut foo.items;
    items.push(Car { name: "lamp" });
    end(items);
    archive(foo);
}
