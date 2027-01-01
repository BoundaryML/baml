include!("../prelude.rs");
// doc: 42f63cea scope {
fn f() {
    std::thread::scope(|s| {
        let job = s.spawn(|| vec![1, 2]);
        let twin = job.clone(); //~ ERR E0599
        end(job);
    });
}
