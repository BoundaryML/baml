include!("../prelude.rs");
// doc: 83fa49d0 own airlock = Mutex.new(Rocket { crew: [lamb], name: "Baa-pollo 11" });
fn f(foo: Foo) {
    let q = Mutex::new(foo);
    let peek = {
        let g = q.lock().unwrap();
        || print(&g.items) //~ ERR E0373 ELSE ()
    };
    end(peek);
}
