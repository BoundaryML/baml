include!("../prelude.rs");
// doc: 2297b2f5 scope {
fn f(xs: Vec<i32>) {
    std::thread::scope(|s| {
        s.spawn(move || { archive(xs); });
        print(&xs); //~ ERR E0382
    });
}
