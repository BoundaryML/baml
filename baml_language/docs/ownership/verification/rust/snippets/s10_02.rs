include!("../prelude.rs");
// doc: c2aca39d scope {
// Fine in Rust because `go` captures `rocket` itself. With `rocket` as a parameter, E0521: see adversarial/b01.
fn f(rocket: Foo) {
    std::thread::scope(|s| {
        let go = || { s.spawn(|| { print(&rocket); }); }; //~ ERR accepted:doc-stricter
    });
}
