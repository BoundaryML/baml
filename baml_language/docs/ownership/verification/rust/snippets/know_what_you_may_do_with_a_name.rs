include!("../prelude.rs");
// doc: 1cd3275f borrow mut items = cart.items;
// Rust has no `permission`. This does what each level says you may do.
fn f(mut foo: Foo) {
    let items = &mut foo.items;
    items.push(Car { name: "lamp" });
    end(items);
    archive(foo);
}
