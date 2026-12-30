include!("../prelude.rs");
// doc: 7c24962b own report = () -> |own rocket| { print(rocket); };
fn f(foo: Foo) {
    let report = move || print(&foo);
    let second = report.clone(); //~ ERR E0277
}
