include!("../prelude.rs");
// doc: d072f3e9 scope {
// Fine in Rust because `go` captures `cart` itself. With `cart` as a parameter, E0521: see adversarial/b01.
fn f(cart: Foo) {
    std::thread::scope(|s| {
        let go = || { s.spawn(|| { print(&cart); }); }; //~ ERR accepted:doc-stricter
    });
}
