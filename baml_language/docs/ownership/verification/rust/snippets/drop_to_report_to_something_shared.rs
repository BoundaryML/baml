include!("../prelude.rs");
// doc: d117f31b class Tracked {
struct Tracked { id: i64, log: std::sync::Arc<std::sync::Mutex<Vec<i64>>> }
impl Drop for Tracked { fn drop(&mut self) { let mut log = self.log.lock().unwrap(); log.push(self.id); } }
fn f() {
    let log = std::sync::Arc::new(std::sync::Mutex::new(vec![0]));
    let tracked = Tracked { id: 1, log: log.clone() };
    drop(tracked);
    print(&*log.lock().unwrap());
}
