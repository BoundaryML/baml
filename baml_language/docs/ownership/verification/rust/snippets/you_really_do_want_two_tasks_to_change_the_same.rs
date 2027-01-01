include!("../prelude.rs");
// doc: fa26b6ad own sold = Mutex.new(0);
fn f() {
    let hits = Mutex::new(0);
    std::thread::scope(|s| {
        s.spawn(|| { let mut n = hits.lock().unwrap(); *n += 1; });
        s.spawn(|| { let mut n = hits.lock().unwrap(); *n += 1; });
    });
}
