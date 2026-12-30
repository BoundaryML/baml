include!("../prelude.rs");
// doc: 231c95f3 spawn detached { print(rocket); };  // error: a detached task can't borrow `rocket`
fn f(foo: Foo) {
    std::thread::spawn(|| { print(&foo); }); //~ ERR E0373
}
