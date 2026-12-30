include!("../prelude.rs");
// doc: 50bd33c0 borrow items = {
fn f(car: Car) {
    let items = {
        let basket = &Foo::new(car);
        &basket.items //~ ERR E0716 @earlier ELSE 0
    };
    end(items);
}
