include!("../prelude.rs");
// what: borrow show = () -> { print(n); }; n += 1; show() (numbers are copied in, so it prints the old n)
// doc: accept
// rust: E0506
// kind: doc looser but sound (`move` makes Rust accept it)
fn f(mut n: i32) { let show = || print(&n); n += 1; show(); }
