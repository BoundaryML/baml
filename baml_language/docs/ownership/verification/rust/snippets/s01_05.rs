include!("../prelude.rs");
// doc: 495464eb own rocket = Rocket { crew: [lamb], name: "Baa-pollo 11" };
fn f(car: Car) {
    let foo = Foo { items: vec![car], name: "garage" };
    print(&car); //~ ERR E0382
}
