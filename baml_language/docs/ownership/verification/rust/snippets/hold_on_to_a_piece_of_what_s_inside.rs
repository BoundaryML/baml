include!("../prelude.rs");
// doc: afbc73df own shared = Mutex.new(Cart { items: [item], customer: "Ada" });
// Rust quietly keeps an unnamed lock to the end of the block here; through a call it is E0716 (a06).
fn f(car: Car) {
    let bx = Mutex::new(Foo { items: vec![car], name: "garage" });
    let c = &mut bx.lock().unwrap().items[0]; //~ ERR accepted:doc-stricter
    let mut inside = bx.lock().unwrap();
    let d = &mut inside.items[0];
}
