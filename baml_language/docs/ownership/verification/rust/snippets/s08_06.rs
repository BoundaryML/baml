include!("../prelude.rs");
// doc: 07fb8b44 while (stage > 0) {
fn f(mut n: i32, xs: Vec<i32>) {
    while n > 0 {
        archive(xs); //~ ERR E0382
        n -= 1;
    }
}
