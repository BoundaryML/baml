include!("../prelude.rs");
// doc: 255b6ec2 while (quantity > 0) {
fn f(mut n: i32, xs: Vec<i32>) {
    while n > 0 {
        archive(xs); //~ ERR E0382
        n -= 1;
    }
}
