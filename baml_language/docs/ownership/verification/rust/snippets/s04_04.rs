include!("../prelude.rs");
// doc: cf96fada borrow lamb = rocket.seat(0);     // `seat` loans { mut self.crew }
// Field passed itself. With a real `&mut self` method rustc also rejects `foo.name`: see adversarial/a01.
fn f(mut foo: Foo) {
    let car: &Car = get_mut(&mut foo.items, 0);
    print(foo.name);
    print(&foo.items); //~ ERR E0502
    end(car);
    print(&foo.items);
}
