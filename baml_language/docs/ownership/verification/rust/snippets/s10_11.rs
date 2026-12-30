include!("../prelude.rs");
// doc: a6aa4ab8 scope {
fn f(xs: Vec<i32>) {
    std::thread::scope(|s| {
        s.spawn(move || { archive(xs); });
        print(&xs); //~ ERR E0382
    });
}
