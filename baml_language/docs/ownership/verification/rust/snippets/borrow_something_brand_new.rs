include!("../prelude.rs");
// doc: baffc463 borrow extras = [1, 2, 3];
fn f() {
    let lamps = &vec![1, 2, 3];
    print(lamps);
}
