include!("../prelude.rs");
// doc: 5f3ee07c if (borrow [mut first, .., mut last] = cart.items) {
fn f(mut foo: Foo, car: Car) {
    if let [first, .., last] = &mut foo.items[..] {
        first.name = "lamp";
        last.name = "mug";
        foo.items.push(car); //~ ERR E0499
        end(first);
    }
}
