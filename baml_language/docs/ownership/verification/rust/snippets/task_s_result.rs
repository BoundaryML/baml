include!("../prelude.rs");
// doc: 4c8e8607 scope {
fn f(foo: Foo) {
    std::thread::scope(|s| {
        let job = s.spawn(|| foo.car_counts());
        let n = job.join().unwrap();
        print(&job.join().unwrap()); //~ ERR E0382
        print(&n);
    });
}
