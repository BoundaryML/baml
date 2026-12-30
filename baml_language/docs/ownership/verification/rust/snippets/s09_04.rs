include!("../prelude.rs");
// doc: 7aa2d79a borrow report = () -> { print(rocket); };
fn f(mut foo: Foo) {
    let show = || { print(&foo); };
    show();
    foo.register(0, "sam"); //~ ERR E0502
    show();
}
