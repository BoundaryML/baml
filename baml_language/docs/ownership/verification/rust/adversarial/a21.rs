include!("../prelude.rs");
// what: closure captured in a view, source changed, view's closure called
// doc: reject
// rust: E0502
// kind: agree
struct Btn<'a> { on: &'a dyn Fn() }
fn f(mut foo: Foo) { let show = || print(&foo); let b = Btn { on: &show }; foo.register(0, "x"); (b.on)(); }
