include!("../prelude.rs");
// doc: 10b3206e own list = [1, 2];
fn f() {
    let list = vec![1, 2];
    drop(list);
    print(&list); //~ ERR E0382
}
