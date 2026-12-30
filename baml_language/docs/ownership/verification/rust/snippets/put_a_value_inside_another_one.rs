include!("../prelude.rs");
// doc: 87cd6f59 own cart = Cart { items: [item], customer: "Ada" };
fn f(car: Car) {
    let foo = Foo { items: vec![car], name: "garage" };
    print(&car); //~ ERR E0382
}
