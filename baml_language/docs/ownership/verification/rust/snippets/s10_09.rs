include!("../prelude.rs");
// doc: 7c6fd57e own airlock = Mutex.new(Rocket { crew: [lamb], name: "Baa-pollo 11" });
// Rust quietly keeps an unnamed lock to the end of the block here; through a call it is E0716 (a06).
fn f(car: Car) {
    let bx = Mutex::new(Foo { items: vec![car], name: "garage" });
    let c = &mut bx.lock().unwrap().items[0]; //~ ERR accepted:doc-stricter
    let mut inside = bx.lock().unwrap();
    let d = &mut inside.items[0];
}
