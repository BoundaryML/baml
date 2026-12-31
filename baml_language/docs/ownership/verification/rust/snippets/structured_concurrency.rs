include!("../prelude.rs");
// doc: 8f18ab7c scope {
fn f(foo: Foo) {
    std::thread::scope(|s| {
        let a = s.spawn(|| foo.car_counts());
        let b = s.spawn(|| foo.car_counts());
        print(&a.join().unwrap()); print(&b.join().unwrap());
    });
}
