include!("../prelude.rs");
// doc: 5bcd467f own radio = Channel.new();
fn f() {
    let (tx, rx) = std::sync::mpsc::channel::<Vec<i32>>();
    std::thread::scope(|s| {
        s.spawn(move || { tx.send(vec![1, 2]).unwrap(); });
        print(&rx.recv().unwrap());
    });
}
