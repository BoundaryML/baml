include!("../prelude.rs");
// doc: 6f509988 process_spawn |own fuel| {
fn f(xs: Vec<i32>) {
    std::thread::spawn(move || {
        std::thread::scope(|s| { s.spawn(|| print(&xs)); s.spawn(|| print(&xs)); });
    });
}
