include!("../prelude.rs");
// what: view with one borrowed and one local part, loaned: own t = [1]; borrow mut z = Zip{first: a, second: t, curr: 0}; loan z
// doc: accept
// rust: E0515
// kind: doc allows more (what a `loan` leaves behind waits; Rust needs a guard type that owns it)
fn mk(a: &Vec<i32>) -> ZipV<'_, i32, i32> { let t = vec![1]; let z = zip(a, &t); z }
