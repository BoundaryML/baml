include!("../prelude.rs");
// doc: b0bdebf8 own eject = () -> |own fuel| { jettison(own fuel); };
fn f(xs: Vec<i32>) {
    let finish = move || { archive(xs); };
    finish();
    finish(); //~ ERR E0382
}
