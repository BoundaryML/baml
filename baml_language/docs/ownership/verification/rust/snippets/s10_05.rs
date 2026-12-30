include!("../prelude.rs");
// doc: 5e4eb7a1 scope {
fn f(mut xs: Vec<i32>) {
    std::thread::scope(|s| {
        s.spawn(|| { xs.push(1); });
        s.spawn(|| { xs.push(2); }); //~ ERR E0499
    });
}
