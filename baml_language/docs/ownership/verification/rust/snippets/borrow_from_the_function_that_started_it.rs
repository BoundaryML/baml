include!("../prelude.rs");
// doc: eb8a3a23 process_spawn { print(rocket); };  // error: a background task cannot borrow
fn f(foo: Foo, mut xs: Vec<i32>) {
    std::thread::spawn(|| print(&foo)); //~ ERR E0373
    std::thread::spawn(|| xs.push(1)); //~ ERR E0373
}
