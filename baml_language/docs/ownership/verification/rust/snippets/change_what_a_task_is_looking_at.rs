include!("../prelude.rs");
// doc: 27c5b855 scope {
fn f(mut foo: Foo) {
    std::thread::scope(|s| {
        let a = s.spawn(|| foo.car_counts());
        foo.register(0, "sam"); //~ ERR E0502
    });
    foo.register(0, "sam");
}
