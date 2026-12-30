include!("../prelude.rs");
// what: view with one borrowed and one local part, loaned: own t = [1]; borrow mut z = Zip{first: a, second: t, curr: 0}; loan z
// doc: reject
// rust: E0515
// kind: agree
fn mk(a: &Vec<i32>) -> ZipV<'_, i32, i32> { let t = vec![1]; let z = zip(a, &t); z }
