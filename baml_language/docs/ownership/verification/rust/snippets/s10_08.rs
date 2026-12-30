include!("../prelude.rs");
// doc: b7d25172 own launches = Mutex.new(0);
fn f() {
    let hits = Mutex::new(0);
    std::thread::scope(|s| {
        s.spawn(|| { let mut n = hits.lock().unwrap(); *n += 1; });
        s.spawn(|| { let mut n = hits.lock().unwrap(); *n += 1; });
    });
}
