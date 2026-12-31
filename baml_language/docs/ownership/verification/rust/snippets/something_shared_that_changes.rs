include!("../prelude.rs");
// doc: 8c728467 global sold = Mutex.new(0);
static LAUNCHES: Mutex<i32> = Mutex::new(0);
fn sell() { let mut n = LAUNCHES.lock().unwrap(); *n += 1; }
fn f() { std::thread::spawn(|| sell()); sell(); }
