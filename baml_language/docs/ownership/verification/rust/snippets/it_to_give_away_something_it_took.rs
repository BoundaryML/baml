include!("../prelude.rs");
// doc: e0951123 own finish = () -> |own prices| { archive(own prices); };
fn f(xs: Vec<i32>) {
    let finish = move || { archive(xs); };
    finish();
    finish(); //~ ERR E0382
}
