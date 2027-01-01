include!("../prelude.rs");
// doc: cf811d71 own shared = Mutex.new(Cart { items: [item], customer: "Ada" });
fn f(foo: Foo) {
    let q = Mutex::new(foo);
    let peek = {
        let g = q.lock().unwrap();
        || print(&g.items) //~ ERR E0373 ELSE ()
    };
    end(peek);
}
