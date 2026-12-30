include!("../prelude.rs");
// doc: bd322860 borrow crew = rocket.crew;
fn f(mut foo: Foo) {
    let items = &foo.items;
    foo = Foo { items: vec![], name: "new" }; //~ ERR E0506
    end(items); // `items` lasts to the end of the block in the doc
}
