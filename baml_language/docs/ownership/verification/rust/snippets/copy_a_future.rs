include!("../prelude.rs");
// doc: 2fb188b7 scope {
fn f() {
    std::thread::scope(|s| {
        let job = s.spawn(|| vec![1, 2]);
        let twin = job.clone(); //~ ERR E0599
        end(job);
    });
}
