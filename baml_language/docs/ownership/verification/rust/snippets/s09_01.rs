include!("../prelude.rs");
// doc: b0003cd6 fuel.for_each((x) -> { print(rocket, x); });  // looks at `rocket`
fn f(xs: Vec<i32>, foo: Foo) { for_each(&xs, |x| { print(&foo); print(&x); }); }
