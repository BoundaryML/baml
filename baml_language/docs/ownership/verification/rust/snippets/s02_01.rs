include!("../prelude.rs");
// doc: 2947fe09 function roll_call(rocket: Rocket) -> int {
fn total(foo: &Foo) -> usize { foo.car_counts() }
fn f(mut foo: Foo) { let n = total(&foo); foo.register(0, "sam"); }
