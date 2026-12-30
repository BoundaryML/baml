include!("../prelude.rs");
// doc: 5bc5eacb own report = () -> |own rocket| { print(rocket); };
fn f(foo: Foo) {
    let show = move || { print(&foo); };
    show();
    show();
    print(&foo); //~ ERR E0382
}
