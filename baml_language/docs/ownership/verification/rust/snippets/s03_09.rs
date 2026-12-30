include!("../prelude.rs");
// doc: 106d6b3a borrow crew = rocket.crew;
fn f(foo: Foo) {
    let items = &foo.items;
    let other = foo; //~ ERR E0505
    end(items); // `items` lasts to the end of the block in the doc
}
