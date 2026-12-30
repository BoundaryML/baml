include!("../prelude.rs");
// doc: 4c52d35e borrow x = rocket.crew;
// A shared `y` copies `x` in Rust and does not depend on the name `x`. (With `&mut`, E0505: see a02.)
fn f(foo: Foo) {
    let x = &foo.items;
    let y = x;
    end(x); //~ ERR accepted:doc-stricter
    print(y);
}
