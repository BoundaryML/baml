include!("../prelude.rs");
// doc: ff2d0ff3 function renamer(mut rocket: Rocket) -> mut (string) -> void lends mut { mut rocket } {
fn adder<'a>(foo: &'a mut Foo) -> impl FnMut(Str) + 'a { let f = move |name: Str| { foo.register(0, name); }; f }
