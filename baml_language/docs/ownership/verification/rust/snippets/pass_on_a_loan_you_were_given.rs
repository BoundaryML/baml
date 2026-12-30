include!("../prelude.rs");
// doc: 2c28dc98 function featured(mut cart: Cart) -> Item lends mut { mut cart.items } {
fn front(foo: &mut Foo) -> &mut Car { get_mut(&mut foo.items, 0) }
