include!("../prelude.rs");
// doc: 9c6fc4e9 borrow items = cart.items;
fn f(mut foo: Foo) {
    let items = &foo.items;
    foo = Foo { items: vec![], name: "new" }; //~ ERR E0506
    end(items); // `items` lasts to the end of the block in the doc
}
