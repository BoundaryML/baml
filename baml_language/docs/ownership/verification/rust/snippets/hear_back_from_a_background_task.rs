include!("../prelude.rs");
// doc: 0c27a1b5 own inbox = Channel.new();
fn f(xs: Vec<i32>) {
    let (tx, out) = std::sync::mpsc::channel();
    std::thread::spawn(move || { tx.send(xs).unwrap(); });
    let back: Vec<i32> = out.recv().unwrap();
}
