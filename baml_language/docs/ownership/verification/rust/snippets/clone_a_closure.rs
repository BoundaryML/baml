include!("../prelude.rs");
// doc: 2484c105 own report = () -> |own cart| { print(cart); };
fn f(foo: Foo) {
    let report = move || print(&foo);
    let second = report.clone(); //~ ERR E0277
}
