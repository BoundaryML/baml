include!("../prelude.rs");
// doc: 042e0984 while (quantity > 0) {
fn f(mut xs: Vec<i32>, mut n: i32) {
    while n > 0 {
        if xs.len() > 3 { archive(xs); break; }
        xs.push(n);
    }
    print(&xs); //~ ERR E0382
}
