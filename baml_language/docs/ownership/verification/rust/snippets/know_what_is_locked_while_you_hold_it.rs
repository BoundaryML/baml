include!("../prelude.rs");
// doc: 01d28637 borrow item = cart.item(0);       // `item` lends mut { mut self.items }
// Field passed itself. With a real `&mut self` method rustc also rejects `foo.name`: see adversarial/a01.
fn f(mut foo: Foo) {
    let car: &Car = get_mut(&mut foo.items, 0);
    print(foo.name);
    print(&foo.items); //~ ERR E0502
    end(car);
    print(&foo.items);
}
