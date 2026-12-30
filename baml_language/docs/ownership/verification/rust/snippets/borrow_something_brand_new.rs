include!("../prelude.rs");
// doc: 8970a891 borrow snacks = [1, 2, 3];
fn f() {
    let snacks = &vec![1, 2, 3];
    print(snacks);
}
