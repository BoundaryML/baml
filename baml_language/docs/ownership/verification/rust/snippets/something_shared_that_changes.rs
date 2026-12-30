include!("../prelude.rs");
// doc: ca65e9cb immortal launches = Mutex.new(0);
static LAUNCHES: Mutex<i32> = Mutex::new(0);
fn launch() { let mut n = LAUNCHES.lock().unwrap(); *n += 1; }
fn f() { std::thread::spawn(|| launch()); launch(); }
