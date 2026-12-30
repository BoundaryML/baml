include!("../prelude.rs");
// doc: 0a51497c own radio = Channel.new();
fn f(xs: Vec<i32>) {
    let (tx, out) = std::sync::mpsc::channel();
    std::thread::spawn(move || { tx.send(xs).unwrap(); });
    let back: Vec<i32> = out.recv().unwrap();
}
