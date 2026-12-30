include!("../prelude.rs");
// doc: c0acb91d function renamer(mut rocket: Rocket) -> mut (string) -> void loans { mut rocket } {
fn adder<'a>(foo: &'a mut Foo) -> impl FnMut(Str) + 'a { let f = move |name: Str| { foo.register(0, name); }; f }
