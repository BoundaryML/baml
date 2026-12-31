include!("../prelude.rs");
// doc: bab292fd own report = () -> { print(cart); };  // error: this closure borrows `cart`
// "Owned" = free to go anywhere = 'static.
fn f(foo: Foo) {
    let show: Box<dyn Fn() + 'static> = Box::new(|| { print(&foo); }); //~ ERR E0597
}
