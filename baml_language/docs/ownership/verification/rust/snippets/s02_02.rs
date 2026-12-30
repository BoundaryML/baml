include!("../prelude.rs");
// doc: f2b2eeba own lamb = Lamb { name: "Dolly" };
fn f() {
    let car = Car { name: "kai" };
    let foo = Foo::new(car);
    print(&car); //~ ERR E0382
}
