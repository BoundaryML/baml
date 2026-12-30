include!("../prelude.rs");
// doc: 574d9be7 borrow mut lamb = rocket.seat(0);  // `seat` loans { mut self.crew }
fn f(mut foo: Foo) { let car = get_mut(&mut foo.items, 0); car.name = "sam"; }
