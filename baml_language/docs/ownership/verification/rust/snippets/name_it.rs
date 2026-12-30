include!("../prelude.rs");
// doc: 383d46af borrow report = () -> { print(cart); };
fn f(mut foo: Foo) {
    let show = || { print(&foo); };
    show();
    foo.register(0, "sam"); //~ ERR E0502
    show();
}
