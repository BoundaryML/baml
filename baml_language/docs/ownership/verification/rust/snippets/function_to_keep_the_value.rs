include!("../prelude.rs");
// doc: 4cd90147 own item = Item { name: "Mug" };
fn f() {
    let car = Car { name: "kai" };
    let foo = Foo::new(car);
    print(&car); //~ ERR E0382
}
