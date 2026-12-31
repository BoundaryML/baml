// doc: cb79e89e class Log {
// `drop(log)` stands for the doc's `log.drop()`: Rust has no direct call (E0040), and this does the same thing.
struct Log { lines: Vec<i64> }
impl Drop for Log {
    fn drop(&mut self) { println!("writing {:?}", self.lines); }
}

fn peek(log: &Log) {
    drop::<Log>(*log); //~ ERR E0507
}

fn main() {
    let log = Log { lines: vec![1, 2] };
    peek(&log);
    drop(log);
    println!("{:?}", log.lines); //~ ERR E0382
}
