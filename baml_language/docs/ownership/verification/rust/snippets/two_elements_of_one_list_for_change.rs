include!("../prelude.rs");
// doc: aafdb142 borrow mut a = cart.items[0];
fn f(mut foo: Foo) {
    let a = &mut foo.items[0];
    let b = &mut foo.items[1]; //~ ERR E0499
    end(a); // `a` lasts to the end of the block in the doc
}
