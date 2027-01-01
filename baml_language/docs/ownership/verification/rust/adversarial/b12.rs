include!("../prelude.rs");
// what: the closure given to with_open tries to keep the opened Foo's items
// doc: reject
// rust: E0521
// kind: agree
fn with_open(m: &Mutex<Foo>, mut f: impl FnMut(&mut Foo)) { let mut g = m.lock().unwrap(); f(&mut g); }
fn f(m: Mutex<Foo>) { let mut keep: Option<&Vec<Car>> = None; with_open(&m, |foo| { keep = Some(&foo.items); }); end(keep); }
