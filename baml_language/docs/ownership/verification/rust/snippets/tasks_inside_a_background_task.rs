include!("../prelude.rs");
// doc: 3733850d process_spawn |own prices| {
fn f(xs: Vec<i32>) {
    std::thread::spawn(move || {
        std::thread::scope(|s| { s.spawn(|| print(&xs)); s.spawn(|| print(&xs)); });
    });
}
