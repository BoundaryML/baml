include!("../prelude.rs");
// doc: ce3539f9 borrow items = cart.items;
fn f(foo: Foo) {
    let items = &foo.items;
    let other = foo; //~ ERR E0505
    end(items); // `items` lasts to the end of the block in the doc
}
