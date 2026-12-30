include!("../prelude.rs");
// doc: 47c583e6 own report = () -> { print(rocket); };  // error: this closure borrows `rocket`
// "Owned" = free to go anywhere = 'static.
fn f(foo: Foo) {
    let show: Box<dyn Fn() + 'static> = Box::new(|| { print(&foo); }); //~ ERR E0597
}
