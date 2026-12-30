include!("../prelude.rs");
// doc: 7c442965 scope {
fn f() {
    std::thread::scope(|s| {
        let part = vec![1, 2];
        s.spawn(|| { print(&part); }); //~ ERR E0373
    });
}
