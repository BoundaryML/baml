include!("../prelude.rs");
// doc: 6e6ddec8 function renamer(mut cart: Cart) -> mut (string) -> void lends mut { mut cart } {
fn adder<'a>(foo: &'a mut Foo) -> impl FnMut(Str) + 'a { let f = move |name: Str| { foo.register(0, name); }; f }
