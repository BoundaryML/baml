include!("../prelude.rs");
// what: for (borrow mut car in foo.items) { spawn |mut car| { car.name = "x"; } }
// doc: reject
// rust: ok
// kind: doc stricter
fn f(mut foo: Foo) { std::thread::scope(|s| { for car in &mut foo.items { s.spawn(move || { car.name = "x"; }); } }); }
