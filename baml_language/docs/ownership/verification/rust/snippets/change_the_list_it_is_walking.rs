include!("../prelude.rs");
// doc: 259b80ca fuel.for_each((x) -> |mut fuel| { fuel.push(x); });  // error: `fuel` is lent for change in the same call
fn f(mut xs: Vec<i32>) {
    for_each(&xs, |x| { xs.push(x); }); //~ ERR E0502
}
