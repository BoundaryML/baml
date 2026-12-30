include!("../prelude.rs");
// doc: bc997788 own radio = Channel.new();
fn f(xs: Vec<i32>) {
    let (tx, out) = std::sync::mpsc::channel();
    std::thread::spawn(move || { tx.send(xs).unwrap(); });
    let back: Vec<i32> = out.recv().unwrap();
}
