include!("../prelude.rs");
// doc: f0332325 prices.for_each((x) -> { print(cart, x); });  // looks at `cart`
fn f(xs: Vec<i32>, foo: Foo) { for_each(&xs, |x| { print(&foo); print(&x); }); }
