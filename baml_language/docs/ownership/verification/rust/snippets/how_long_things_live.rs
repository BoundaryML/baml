include!("../prelude.rs");
// doc: 00c20e5c own a = [1];
fn f() {
    let a = vec![1];
    let b = vec![2];
    let x = smallest(&a, &b);
    let y = x;
    drop(a); //~ ERR E0505
    print(y);
}
