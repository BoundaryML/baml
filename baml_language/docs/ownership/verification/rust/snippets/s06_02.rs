include!("../prelude.rs");
// doc: 5cd9648a own z = Zip { first: [1], second: [2], curr: 0 };
fn f() {
    let mut z = Zip { first: vec![1], second: vec![2], curr: 0 };
    z.curr += 1;
    z.first.push(3); //~ ERR accepted:BAML-only
}
