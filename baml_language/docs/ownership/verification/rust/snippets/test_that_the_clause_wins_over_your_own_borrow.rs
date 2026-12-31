include!("../prelude.rs");
// doc: d63c0221 borrow item = cart.item(0);
// Rust has no `binding_lifetime`. This does what each level says you may do.
fn f(mut foo: Foo) {
    let item: &Car = get_mut(&mut foo.items, 0);
    print(&foo.name);
    print(item);
}
