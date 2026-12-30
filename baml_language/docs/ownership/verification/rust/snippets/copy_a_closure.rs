include!("../prelude.rs");
// doc: 2005dd2f own report = () -> |own cart| { print(cart); };
fn f(foo: Foo) {
    let report = move || print(&foo);
    let second = report.clone(); //~ ERR E0277
}
