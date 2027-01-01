include!("../prelude.rs");
// doc: ecb3f9df own report = () -> |own cart| { print(cart); };
fn f(foo: Foo) {
    let show = move || { print(&foo); };
    show();
    show();
    print(&foo); //~ ERR E0382
}
