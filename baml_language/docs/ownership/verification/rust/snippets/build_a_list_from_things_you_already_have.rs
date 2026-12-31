include!("../prelude.rs");
// doc: 05a206c3 borrow items = [item];
fn f(car: Car) {
    let items = [&car];
    print(&car);
    drop(items);
    let boxed = vec![car];
    print(&car); //~ ERR E0382
}
